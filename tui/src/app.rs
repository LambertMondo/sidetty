//! État de l'application et gestion des événements (clavier, souris, terminaux, git).

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use alacritty_terminal::event::{Event as TermEvent, WindowSize};
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::index::Point;
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{CursorShape, Rgb};
use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::text::Line;

use crate::agents::{self, Agent, InstructionTarget, LogEntry, LogTailer};
use crate::config::{PathLinks, Placement, Settings};
use crate::config::setup::{self, SetupAction, SetupOutcome, SetupState};
use crate::config::state::{self, Session, SessionTab, State};
use crate::config::themes::{self, Theme};
use crate::files::{self, DirEntryItem, DirListing, FileStamp, MdFile, MdRow, PreviewData};
use crate::files::editor;
use crate::files::fuzzy;
use crate::files::search::{self, Engine as SearchEngine, Match as SearchMatch, SearchResult};
use crate::git::{self, Branch, Change, Commit, Group, LocalBranch, Repo, Status};
use crate::git::graph::{self, GraphRow};
use crate::git::worktree::{self, AddMode, ProjectRow, Worktree};
use crate::i18n;
use crate::launch::nested;
use crate::launch::update::{self, Release};
use crate::terminal::keys;
use crate::ui::branch_menu;
use crate::terminal::layout::{Dir, Node, Sep};
use crate::terminal::pane::{Pane, PaneId, Size};
use crate::text::links::{self, Link, LinkKind};
use crate::text::markdown::{self, Block as MdBlock};
use crate::text::select::{Clicks, Selection};
use crate::ui::diff_view::{self, DiffDoc};
use crate::ui::project_menu;
use crate::ui;
use crate::util;

const POLL_OTHERS: Duration = Duration::from_secs(30);
const QUIET_AFTER: Duration = Duration::from_secs(4);
const GRAPH_PAGE: usize = 300;
const GIT_WATCH_INTERVAL: Duration = Duration::from_millis(500);
const AGENTS_POLL_ACTIVE: Duration = Duration::from_secs(1);
const AGENTS_POLL_ALL: Duration = Duration::from_secs(5);
const AGENTS_CLEANUP_INTERVAL: Duration = Duration::from_secs(3600);
const AGENT_LOG_POLL: Duration = Duration::from_millis(350);
const FILES_POLL_INTERVAL: Duration = Duration::from_secs(3);
const VIEWER_CHECK_INTERVAL: Duration = Duration::from_secs(1);
/// Cadence d'interrogation des commandes au premier plan (fin de commande longue).
const CMD_WATCH_INTERVAL: Duration = Duration::from_millis(500);
/// Cadence de redessin pendant qu'un agent tourne (indicateur animé, durées) : pas 60 images/s.
const AGENTS_ANIM: Duration = Duration::from_millis(250);
/// Délai maximal entre deux clics gauches pour un double ou triple clic.
const MULTI_CLICK_WINDOW: Duration = Duration::from_millis(400);
/// Délai maximal entre deux clics sur un onglet pour ouvrir le renommage.
const TAB_DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// Pause entre Échap et la commande envoyée à un éditeur déjà ouvert.
const EDITOR_ESC_DELAY: Duration = Duration::from_millis(60);
/// Délai après la dernière frappe avant de lancer la recherche dans le projet.
const PROJECT_SEARCH_DEBOUNCE: Duration = Duration::from_millis(250);
/// Nombre minimal de caractères pour lancer une recherche dans le projet.
const PROJECT_SEARCH_MIN_CHARS: usize = 2;

pub enum AppEvent {
    Input(Event),
    /// Notification du bureau cliquée : affiche ce projet.
    NotificationClicked(PathBuf),
    /// Le flux d'entrée du terminal s'est fermé (EOF ou déconnexion).
    InputClosed,
    Term(PaneId, TermEvent),
    Git(GitMsg),
    Agents(AgentsMsg),
    Files(FilesMsg),
    /// Octets à écrire plus tard dans un terminal (ex. commande envoyée à l'éditeur après Échap).
    PaneWrite(PaneId, Vec<u8>),
    /// Ouvre une cible dans l'éditeur, une fois calculée hors du fil de l'interface.
    OpenEditor { project: PathBuf, target: editor::Target },
    /// Étape du téléchargement de Helix par sidetty (fenêtre de progression).
    HelixProgress(u64, editor::HelixProgress),
    /// Fin du téléchargement de Helix par sidetty : chemin de `hx`, ou message d'erreur.
    HelixDownloaded(u64, Result<PathBuf, String>),
    /// sidetty lancé depuis un de nos terminaux : où ouvrir ses dossiers (réponse sur le flux).
    NestedLaunch(nested::Request, Option<UnixStream>),
    /// Réponse de la vérification des mises à jour (`None` : échec, réessai le lendemain).
    UpdateChecked(Option<Release>),
}

/// Nouvelle version publiée : bulle dans le coin et commandes de la palette.
#[derive(Default)]
pub struct UpdateState {
    pub release: Option<Release>,
    /// Bulle affichée (fermée par ×, revient au prochain lancement).
    pub popup: bool,
    checking: bool,
    /// Dernière vérification lancée (`None` : jamais, pas de nouvelle vérification périodique).
    last_check: Option<Instant>,
}

/// Boutons de la bulle de mise à jour.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UpdateButton {
    Install,
    Notes,
    Skip,
    Close,
}

pub enum FilesMsg {
    TreeRefreshed {
        project: PathBuf,
        ignored: HashSet<String>,
        listings: Vec<(String, DirListing)>,
        removed_dirs: Vec<String>,
    },
    DirLoaded {
        project: PathBuf,
        rel_dir: String,
        listing: DirListing,
    },
    MarkdownListed {
        project: PathBuf,
        items: Vec<MdFile>,
    },
    PreviewLoaded {
        project: PathBuf,
        rel_path: String,
        data: PreviewData,
        parsed: Option<Vec<MdBlock>>,
        stamp: Option<FileStamp>,
    },
    ProjectFilesListed {
        project: PathBuf,
        files: Vec<String>,
    },
    ProjectSearchDone {
        project: PathBuf,
        id: u64,
        query: String,
        regex: bool,
        result: SearchResult,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GitTab {
    Changes,
    Files,
    Markdown,
}

#[derive(Clone, Debug)]
pub enum TreeRowKind {
    Entry(DirEntryItem),
    Truncated(usize),
    Unreadable,
    Loading,
}

#[derive(Clone, Debug)]
pub struct TreeRow {
    pub depth: usize,
    pub parent_dir: String,
    pub kind: TreeRowKind,
}

impl TreeRow {
    pub fn key_path(&self) -> Option<&str> {
        match &self.kind {
            TreeRowKind::Entry(e) => Some(e.rel_path.as_str()),
            _ => None,
        }
    }
}

pub struct ViewerState {
    pub rel_path: String,
    pub full_path: PathBuf,
    pub data: Option<PreviewData>,
    pub parsed: Option<Vec<MdBlock>>,
    pub last_stamp: Option<FileStamp>,
    pub deleted: bool,
    pub loading: bool,
    pub inflight: bool,
    pub scroll: usize,
    pub at_bottom: bool,
    pub cache_width: usize,
    pub cache_version: u64,
    pub content_version: u64,
    pub cached_lines: Vec<Line<'static>>,
    pub line_starts: Vec<usize>,
    pub target_line: Option<usize>,
    pub scroll_to_target: bool,
}

impl ViewerState {
    fn new(rel_path: String, full_path: PathBuf, target_line: Option<usize>) -> ViewerState {
        ViewerState {
            rel_path,
            full_path,
            data: None,
            parsed: None,
            last_stamp: None,
            deleted: false,
            loading: true,
            inflight: false,
            scroll: 0,
            at_bottom: false,
            cache_width: 0,
            cache_version: 0,
            content_version: 1,
            cached_lines: Vec::new(),
            line_starts: Vec::new(),
            target_line,
            scroll_to_target: target_line.is_some(),
        }
    }
}

pub enum AgentsMsg {
    Scanned { by_project: HashMap<PathBuf, Vec<Agent>> },
    LogChunk {
        project: PathBuf,
        key: String,
        reset: bool,
        entries: Vec<LogEntry>,
        tailer: LogTailer,
        end_entry: Option<LogEntry>,
    },
}

pub enum GitMsg {
    /// `worktrees` et `branches` : worktrees liés et branches locales, pour un dépôt principal
    /// ouvert à sa racine.
    Status {
        project: ProjectId,
        repo: Option<Repo>,
        status: Option<Result<Status, String>>,
        worktrees: Option<Vec<PathBuf>>,
        branches: Option<Vec<LocalBranch>>,
        cost: Duration,
    },
    Log { project: ProjectId, key: GraphKey, rows: Vec<GraphRow>, count: usize },
    Done { project: ProjectId, desc: String, result: Result<String, String>, success: Option<String>, submitted: Option<String> },
    Branches { project: PathBuf, result: Result<Vec<Branch>, String> },
    Document { project: ProjectId, key: String, result: Result<Box<DiffDoc>, String> },
    AiMessage { project: ProjectId, submitted: String, result: Result<String, String> },
    CommitLookup { project: PathBuf, sha: String, commit: Option<Commit> },
    Worktrees { project: PathBuf, main_repo: PathBuf, result: Result<Vec<Worktree>, String> },
    WorktreeAdded { project: ProjectId, main_repo: PathBuf, folder: PathBuf, result: Result<String, String> },
    WorktreeRemoved { project: ProjectId, main_repo: PathBuf, name: String, result: Result<String, String> },
}

pub type GraphKey = (u64, Option<String>, Option<String>, bool);

/// Les opérations qui modifient le dossier de travail, y compris pull et sync,
/// se partagent le verrou du projet. Fetch et push peuvent avancer en parallèle.
#[derive(Clone, Copy)]
enum GitLock {
    Project,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Activity {
    None,
    Running,
    Done,
    Bell,
}

impl Activity {
    /// La plus importante des deux : cloche, puis sortie en cours, puis sortie terminée.
    pub fn most_urgent(self, other: Activity) -> Activity {
        let rank = |a: Activity| match a {
            Activity::Bell => 3,
            Activity::Running => 2,
            Activity::Done => 1,
            Activity::None => 0,
        };
        if rank(other) > rank(self) { other } else { self }
    }
}

pub enum Tab {
    Term { root: Node, active: PaneId, zoomed: bool, done: bool, name: Option<String> },
    /// Diff ou commit : `diff` prépare les lignes (une colonne ou côte à côte), copiées dans `lines`.
    Doc { key: String, title: String, subtitle: String, lines: Vec<Line<'static>>, scroll: usize, loading: bool, diff: Option<Box<DiffDoc>> },
    Agent {
        key: String,
        agent: Agent,
        entries: Vec<LogEntry>,
        cache: ui::AgentRenderCache,
        prompts_expanded: bool,
        compact: bool,
        scroll: usize,
        follow: bool,
        tailer: LogTailer,
        inflight: bool,
        last_poll: Instant,
        end_appended: bool,
    },
}

/// Une ouverture du projet. Le même chemin peut être rouvert pendant une lecture Git.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProjectId(usize);

pub struct Project {
    id: ProjectId,
    pub path: PathBuf,
    pub name: String,
    pub repo: Option<Repo>,
    pub worktree_of: Option<PathBuf>,
    /// Branches locales d'un dépôt ouvert à sa racine (lignes sous le dépôt), ou None.
    pub branches: Option<Vec<LocalBranch>>,
    pub discovered: bool,
    pub status: Option<Status>,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub activity: Activity,
    pub last_output: Instant,
    /// Dernière alerte du projet, pour regrouper les sonneries rapprochées.
    last_alert: Option<Instant>,
    pub draft: String,
    pub graph: Vec<GraphRow>,
    pub graph_key: Option<GraphKey>,
    pub graph_limit: usize,
    pub graph_has_more: bool,
    pub agents: Vec<Agent>,
    pub last_active_agent: Option<i64>,
    pub expanded_dirs: HashSet<String>,
    pub dir_cache: HashMap<String, DirListing>,
    pub ignored: HashSet<String>,
    pub md_files: Vec<MdFile>,
    /// Dossiers ouverts de l'onglet Markdown (fichiers groupés par dossier).
    pub md_expanded: HashSet<String>,
    pub md_loaded: bool,
    files_inflight: bool,
    md_inflight: bool,
    pub viewer: Option<ViewerState>,
    /// Dernier terminal où sidetty a lancé l'éditeur (réutilisé s'il y tourne encore).
    pub editor_pane: Option<PaneId>,
    /// Terminal de l'éditeur ouvert à la place de l'aperçu, et l'aperçu qu'il remplace (il
    /// revient quand on quitte l'éditeur).
    pub preview_editor: Option<PaneId>,
    viewer_stash: Option<ViewerState>,
    viewer_prev_tab: Option<usize>,
    /// État git de chaque fichier et dossiers modifiés, en chemins relatifs au projet (pour l'arborescence).
    pub file_status: HashMap<String, (char, Group)>,
    pub dirty_dirs: HashSet<String>,
    /// Cache des fichiers du projet pour l'ouverture rapide (invalidé quand l'état git change).
    pub project_files: Option<Vec<String>>,
    project_files_inflight: bool,
    git_status_sig: Option<u64>,
    /// Vrai une fois le projet activé au moins une fois (la session n'est restaurée qu'une fois).
    pub session_initialized: bool,
    /// Sérialise les écritures git de ce dépôt sans bloquer les autres projets.
    write_lock: Arc<Mutex<()>>,
    inflight: bool,
    again: bool,
    refresh_due: Option<Instant>,
    next_auto: Instant,
    last_poll: Instant,
}

impl Project {
    /// Lignes de l'onglet Markdown : dossiers, et fichiers des dossiers ouverts.
    pub fn md_rows(&self) -> Vec<MdRow> {
        files::md_rows(&self.md_files, &self.md_expanded)
    }

    fn new(path: PathBuf) -> Project {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
        let now = Instant::now();
        static NEXT_PROJECT: AtomicUsize = AtomicUsize::new(1);
        Project {
            id: ProjectId(NEXT_PROJECT.fetch_add(1, Ordering::Relaxed)),
            repo: None,
            worktree_of: None,
            branches: None,
            discovered: false,
            path,
            name,
            status: None,
            tabs: Vec::new(),
            active_tab: 0,
            activity: Activity::None,
            last_output: now,
            last_alert: None,
            draft: String::new(),
            graph: Vec::new(),
            graph_key: None,
            graph_limit: GRAPH_PAGE,
            graph_has_more: false,
            agents: Vec::new(),
            last_active_agent: None,
            expanded_dirs: HashSet::new(),
            dir_cache: HashMap::new(),
            ignored: HashSet::new(),
            md_files: Vec::new(),
            md_expanded: HashSet::new(),
            md_loaded: false,
            files_inflight: false,
            md_inflight: false,
            viewer: None,
            editor_pane: None,
            preview_editor: None,
            viewer_stash: None,
            viewer_prev_tab: None,
            file_status: HashMap::new(),
            dirty_dirs: HashSet::new(),
            project_files: None,
            project_files_inflight: false,
            git_status_sig: None,
            session_initialized: false,
            write_lock: Arc::new(Mutex::new(())),
            inflight: false,
            again: false,
            refresh_due: None,
            next_auto: now,
            last_poll: now,
        }
    }

    pub fn tree_rows(&self) -> Vec<TreeRow> {
        let mut out = Vec::new();
        self.collect_tree_rows("", 0, &mut out);
        out
    }

    fn collect_tree_rows(&self, rel_dir: &str, depth: usize, out: &mut Vec<TreeRow>) {
        let Some(listing) = self.dir_cache.get(rel_dir) else {
            out.push(TreeRow { depth, parent_dir: rel_dir.to_string(), kind: TreeRowKind::Loading });
            return;
        };
        if listing.unreadable {
            out.push(TreeRow { depth, parent_dir: rel_dir.to_string(), kind: TreeRowKind::Unreadable });
            return;
        }
        for entry in &listing.entries {
            out.push(TreeRow { depth, parent_dir: rel_dir.to_string(), kind: TreeRowKind::Entry(entry.clone()) });
            if entry.can_expand() && self.expanded_dirs.contains(&entry.rel_path) {
                self.collect_tree_rows(&entry.rel_path, depth + 1, out);
            }
        }
        if listing.truncated > 0 {
            out.push(TreeRow { depth, parent_dir: rel_dir.to_string(), kind: TreeRowKind::Truncated(listing.truncated) });
        }
    }

    pub fn active_agents_count(&self) -> usize {
        agents::active_count(&self.agents)
    }

    pub fn visible_agents(&self, now: i64) -> Vec<&Agent> {
        agents::panel_agents(&self.agents, self.last_active_agent, now)
    }

    fn change_count(&self) -> usize {
        self.status.as_ref().map_or(0, Status::change_count)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Main,
    Sidebar,
    Viewer,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Projects,
    Agents,
    Changes,
    Graph,
}

/// Carte de la barre latérale pouvant être repliée sur sa ligne de titre (partie B).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Card {
    Projects,
    Agents,
    Git,
    Graph,
}

impl Card {
    pub const ALL: [Card; 4] = [Card::Projects, Card::Agents, Card::Git, Card::Graph];

    pub fn as_str(self) -> &'static str {
        match self {
            Card::Projects => "projects",
            Card::Agents => "agents",
            Card::Git => "git",
            Card::Graph => "graph",
        }
    }

    pub fn from_str(s: &str) -> Option<Card> {
        match s {
            "projects" => Some(Card::Projects),
            "agents" => Some(Card::Agents),
            "git" => Some(Card::Git),
            "graph" => Some(Card::Graph),
            _ => None,
        }
    }

    pub fn from_section(section: Section) -> Card {
        match section {
            Section::Projects => Card::Projects,
            Section::Agents => Card::Agents,
            Section::Changes => Card::Git,
            Section::Graph => Card::Graph,
        }
    }
}

/// Section suivante ou précédente dans la barre latérale en sautant les cartes repliées.
pub fn next_section(current: Section, has_agents: bool, collapsed: &HashSet<Card>, forward: bool) -> Option<Section> {
    let mut order = Vec::with_capacity(4);
    order.push(Section::Projects);
    if has_agents {
        order.push(Section::Agents);
    }
    order.push(Section::Changes);
    order.push(Section::Graph);
    let pos = order.iter().position(|&s| s == current).unwrap_or(0);
    let n = order.len();
    for step in 1..=n {
        let idx = if forward { (pos + step) % n } else { (pos + n - step) % n };
        let cand = order[idx];
        if !collapsed.contains(&Card::from_section(cand)) {
            return Some(cand);
        }
    }
    None
}

/// Cible cliquable dans le rail fin (partie A).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RailHit {
    Expand,
    Project(usize),
    Agents,
    Git,
}

#[derive(Default, Clone)]
pub struct TextInput {
    pub text: String,
    pub cursor: usize,
}

impl TextInput {
    pub fn new(text: &str) -> TextInput {
        TextInput { text: text.to_string(), cursor: text.len() }
    }
    fn insert(&mut self, c: char) {
        self.text.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }
    fn insert_str(&mut self, s: &str) {
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }
    fn backspace(&mut self) {
        if let Some(prev) = self.text[..self.cursor].chars().next_back() {
            self.cursor -= prev.len_utf8();
            self.text.remove(self.cursor);
        }
    }
    fn delete(&mut self) {
        if self.cursor < self.text.len() {
            self.text.remove(self.cursor);
        }
    }
    fn left(&mut self) {
        if let Some(prev) = self.text[..self.cursor].chars().next_back() {
            self.cursor -= prev.len_utf8();
        }
    }
    fn right(&mut self) {
        if let Some(next) = self.text[self.cursor..].chars().next() {
            self.cursor += next.len_utf8();
        }
    }
    fn home(&mut self) {
        self.cursor = self.text[..self.cursor].rfind('\n').map(|i| i + 1).unwrap_or(0);
    }
    fn end(&mut self) {
        self.cursor = self.text[self.cursor..].find('\n').map(|i| self.cursor + i).unwrap_or(self.text.len());
    }
    /// Gère les touches d'édition communes ; renvoie true si la touche a été utilisée.
    fn edit(&mut self, key: &KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('u') if ctrl => {
                self.text.clear();
                self.cursor = 0;
            }
            KeyCode::Char(c) if !ctrl && !alt => self.insert(c),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Left => self.left(),
            KeyCode::Right => self.right(),
            KeyCode::Home => self.home(),
            KeyCode::End => self.end(),
            _ => return false,
        }
        true
    }
}

pub enum Pending {
    Discard(Vec<Change>),
    RemoveProject(PathBuf),
    Quit,
    ClosePane(PaneId),
    CloseTab(usize),
    Merge { name: String, remote: bool },
    DeleteBranch(String),
    AbortOperation(String),
    WriteInstructions(PathBuf),
    StopAgent { agent: Agent, force: bool },
    RemoveWorktree { path: PathBuf, main_repo: PathBuf, check_running: bool },
}

/// Branche sur laquelle basculer le dossier : locale, distante (`origin/x`) ou nouvelle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SwitchKind {
    Local,
    Remote,
    Create,
}

/// Choix de la fenêtre « basculer ce dossier ? », quand un programme ou un agent y travaille.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SwitchChoice {
    Worktree,
    Switch,
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ContextAction {
    Copy,
    Paste,
    SelectAll,
    OpenLink,
    OpenInEditor,
    CopyLink,
    SplitRight,
    SplitDown,
    NewTab,
    ClosePane,
    // Menu d'un projet (le projet visé est le projet actif : le clic droit l'active).
    ProjectNewTab,
    ProjectQuickOpen,
    ProjectSearch,
    ProjectEditor,
    ProjectNewWorktree,
    ProjectRemoveWorktree,
    ProjectRemove,
    // Menu d'une branche de la liste des projets (la branche visée est dans `branch_menu_target`).
    BranchOpenProject,
    BranchOpenWorktree,
    BranchNewWorktree,
    BranchSwitch,
    // Menu de la fenêtre borderless (clic droit sur un espace vide, quand le bureau n'a pas le sien).
    #[cfg_attr(not(feature = "window"), allow(dead_code))]
    WindowMinimize,
    #[cfg_attr(not(feature = "window"), allow(dead_code))]
    WindowMaximize,
    #[cfg_attr(not(feature = "window"), allow(dead_code))]
    WindowFullscreen,
}

/// Entrée de menu contextuel ; `shortcut` (traduit, vide s'il n'y en a pas) s'affiche à droite.
#[derive(Clone, Debug)]
pub enum ContextEntry {
    Item { label: &'static str, shortcut: &'static str, action: ContextAction, enabled: bool },
    Separator,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaneModeKind {
    Move,
    Resize,
}

/// Un candidat étiqueté en mode « étiquettes » (Alt+Maj+U).
#[derive(Clone, Debug)]
pub struct Hint {
    pub label: String,
    pub link: Link,
    pub start: Point,
    pub end: Point,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WorktreeField {
    Branch,
    Folder,
}

pub enum Modal {
    None,
    Message { input: TextInput, amend: bool },
    Branches { filter: TextInput, list: Vec<Branch>, selected: usize, loading: bool },
    AddProject { input: TextInput },
    NewWorktree {
        branch: TextInput,
        folder: TextInput,
        folder_edited: bool,
        focus: WorktreeField,
        main_repo: PathBuf,
        branches: Vec<Branch>,
        selected: usize,
        loading: bool,
    },
    OpenWorktree { list: Vec<Worktree>, selected: usize, loading: bool, main_repo: PathBuf },
    Confirm { title: String, body: String, action: Pending },
    /// Basculer le dossier du projet actif sur `branch` alors qu'un programme ou un agent y travaille.
    SwitchGuard { branch: String, kind: SwitchKind, title: String, body: String, selected: SwitchChoice },
    Error { title: String, body: String, scroll: u16 },
    Help { scroll: u16 },
    Instructions { targets: Vec<InstructionTarget>, selected: usize },
    Palette { filter: TextInput, selected: usize, kind: PaletteKind },
    /// Menu contextuel d'un panneau (`pane`) ou du projet actif (`pane: None`).
    ContextMenu { pane: Option<PaneId>, x: u16, y: u16, link: Option<Link>, items: Vec<ContextEntry>, selected: usize },
    Setup(Box<SetupState>),
    /// Fenêtre de progression du téléchargement de Helix (état dans `App::helix_dl`).
    HelixDownload,
    /// sidetty-tui lancé depuis un de nos terminaux : le lancer dans ce terminal ou dans une
    /// nouvelle fenêtre.
    NestedLaunch {
        dirs: Vec<PathBuf>,
        stream: Option<UnixStream>,
        remember: bool,
        selected: nested::Choice,
    },
    Search { pane: PaneId, input: TextInput, not_found: bool },
    RenameTab { index: usize, input: TextInput },
    PaneMode { kind: PaneModeKind, changed: bool },
    Hints { pane: PaneId, hints: Vec<Hint>, typed: String },
    QuickOpen { project: PathBuf, filter: TextInput, results: Vec<usize>, selected: usize, loading: bool },
    ProjectSearch {
        project: PathBuf,
        engine: Option<SearchEngine>,
        input: TextInput,
        regex: bool,
        matches: Vec<SearchMatch>,
        matched_query: String,
        matched_regex: bool,
        truncated: bool,
        timed_out: bool,
        error: Option<String>,
        selected: usize,
        searching: bool,
        pending_at: Option<Instant>,
        search_id: u64,
        cancel: Option<Arc<AtomicBool>>,
    },
}

/// Téléchargement de Helix lancé par sidetty : étape, erreur éventuelle, demande d'arrêt.
pub struct HelixDownload {
    pub id: u64,
    pub progress: editor::HelixProgress,
    pub error: Option<String>,
    pub cancel: Arc<AtomicBool>,
    /// On y arrive parce qu'aucun éditeur n'a été trouvé.
    pub missing: bool,
    /// Un fichier s'ouvrira dans Helix à la fin.
    pub opens_file: bool,
}

/// Boutons de la fenêtre de téléchargement de Helix.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HelixButton {
    Hide,
    Cancel,
    Retry,
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PaletteKind {
    Commands,
    Themes,
    AgentHistory,
}

/// Une action de l'interface : déclenchée par la palette, un raccourci ou un bouton.
#[derive(Clone, Debug)]
pub enum Action {
    NewTab,
    SplitRight,
    SplitDown,
    ClosePane,
    Zoom,
    Equalize,
    NextTab,
    PrevTab,
    CloseTab,
    Focus(i32, i32),
    AddProject,
    NextProject,
    PrevProject,
    NewWorktree,
    OpenWorktree,
    RemoveWorktree,
    OpenProject(usize),
    AgentsFocus,
    OpenAgent(String),
    StopAgent(String),
    AgentHistory,
    AgentInstructions,
    GitPanel,
    GitChanges,
    FilesTree,
    FilesMarkdown,
    QuickOpen,
    SearchProject,
    CloseViewer,
    CommitMessage,
    Commit,
    CommitPush,
    Amend,
    Generate,
    Sync,
    Pull,
    Push,
    Fetch,
    Branches,
    StageAll,
    UnstageAll,
    Stash,
    StashPop,
    Refresh,
    ToggleAllBranches,
    ToggleSidebar,
    ToggleCard(Card),
    ProjectsHeight(i16),
    SidebarWider,
    SidebarNarrower,
    GraphBigger,
    GraphSmaller,
    ThemeMenu,
    SetTheme(Option<String>),
    SetupAssistant,
    Help,
    OpenPalette,
    Quit,
    SearchTerminal,
    RenameTab,
    MoveTabLeft,
    MoveTabRight,
    MovePaneMode,
    ResizePaneMode,
    Hints,
    EditorOpenViewed,
    /// Diff affiché : bloc modifié suivant, précédent ; côte à côte ou une colonne.
    DiffNext,
    DiffPrev,
    DiffToggleSplit,
    EditorOpenProject,
    InstallHelix,
    RunCommand(usize),
    /// Fenêtre borderless : réduire, maximiser ou restaurer.
    WindowMinimize,
    WindowMaximize,
    /// Nouvelle version : installer, voir les nouveautés, ignorer cette version.
    UpdateInstall,
    UpdateNotes,
    UpdateSkip,
    /// sidetty-tui lancé dans sidetty : oublier le choix mémorisé, redemander à chaque fois.
    NestedAskAgain,
}

/// Demande de l'application à la fenêtre native (traitée par `window::WindowApp`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "window"), allow(dead_code))]
pub enum WindowRequest {
    Minimize,
    ToggleMaximize,
    ToggleFullscreen,
    /// Ramène la fenêtre au premier plan (clic sur une notification).
    Focus,
}

pub struct Entry {
    pub label: String,
    pub keys: String,
    pub action: Action,
}

/// Raccourcis directs : Alt+Maj+lettre, les mêmes lettres que la version GTK.
fn shortcut_action(key: &KeyEvent) -> Option<Action> {
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    if !alt || key.modifiers.contains(KeyModifiers::CONTROL) {
        return None;
    }
    match key.code {
        KeyCode::Char(c) if c.is_ascii_uppercase() || (shift && c.is_ascii_alphabetic()) => {
            Some(match c.to_ascii_uppercase() {
                'A' => Action::AgentsFocus,
                'T' => Action::NewTab,
                'W' => Action::ClosePane,
                'D' => Action::SplitRight,
                'E' => Action::SplitDown,
                'Z' => Action::Zoom,
                'N' => Action::NextTab,
                'P' => Action::PrevTab,
                'O' => Action::AddProject,
                'G' => Action::GitPanel,
                'F' => Action::FilesTree,
                'L' => Action::QuickOpen,
                'M' => Action::SearchProject,
                'X' => Action::OpenPalette,
                'C' => Action::CommitMessage,
                'B' => Action::ToggleSidebar,
                'J' => Action::ProjectsHeight(2),
                'K' => Action::ProjectsHeight(-2),
                'R' => Action::Refresh,
                'H' => Action::Help,
                'Q' => Action::Quit,
                'S' => Action::SearchTerminal,
                'U' => Action::Hints,
                _ => return None,
            })
        }
        KeyCode::Left if shift => Some(Action::Focus(-1, 0)),
        KeyCode::Right if shift => Some(Action::Focus(1, 0)),
        KeyCode::Up if shift => Some(Action::Focus(0, -1)),
        KeyCode::Down if shift => Some(Action::Focus(0, 1)),
        KeyCode::PageDown if shift => Some(Action::NextProject),
        KeyCode::PageUp if shift => Some(Action::PrevProject),
        _ => None,
    }
}

/// Touches de défilement dans l'historique d'un terminal (hors écran alternatif).
fn terminal_scroll_key(key: &KeyEvent, mode: TermMode) -> Option<Scroll> {
    if mode.contains(TermMode::ALT_SCREEN) || key.modifiers != KeyModifiers::SHIFT {
        return None;
    }
    match key.code {
        KeyCode::PageUp => Some(Scroll::PageUp),
        KeyCode::PageDown => Some(Scroll::PageDown),
        KeyCode::Home => Some(Scroll::Top),
        KeyCode::End => Some(Scroll::Bottom),
        _ => None,
    }
}

/// Bordure en cours de déplacement à la souris.
#[derive(Clone)]
pub enum Drag {
    Sidebar,
    Projects,
    Graph { start_y: u16, dragged: bool },
    Viewer,
    Separator(Sep),
    Tab { index: usize, dragged: bool, last_x: u16 },
}

/// Sans accents, en minuscules : « thème » se trouve en tapant « theme ».
pub fn fold(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' | 'À' | 'Â' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' => 'e',
            'î' | 'ï' | 'Î' => 'i',
            'ô' | 'ö' | 'Ô' => 'o',
            'ù' | 'û' | 'ü' | 'Û' => 'u',
            'ç' | 'Ç' => 'c',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

pub fn filter_entries(entries: Vec<Entry>, filter: &str) -> Vec<Entry> {
    let words: Vec<String> = fold(filter).split_whitespace().map(String::from).collect();
    entries.into_iter().filter(|e| {
        let label = fold(&e.label);
        words.iter().all(|w| label.contains(w.as_str()))
    }).collect()
}

/// Texte dessiné par sidetty dont on peut sélectionner une partie à la souris.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Surface {
    Viewer,
    Doc,
    AgentLog,
}

/// Un de ces textes au dernier rendu : sa zone et la première ligne affichée. `stamp` change
/// quand les lignes ne sont plus les mêmes (autre fichier, autre largeur, contenu relu).
#[derive(Clone, Copy)]
pub struct TextView {
    pub surface: Surface,
    pub area: Rect,
    pub top: usize,
    pub stamp: u64,
}

pub struct TextSelection {
    surface: Surface,
    stamp: u64,
    dragging: bool,
    pub range: Selection,
}

/// Zones cliquables mémorisées au dernier rendu.
#[derive(Default)]
pub struct HitMap {
    pub panes: Vec<(PaneId, Rect)>,
    pub tabs: Vec<(usize, Rect)>,
    pub tab_close: Vec<(usize, Rect)>,
    pub new_tab: Option<Rect>,
    pub projects: Vec<(usize, Rect)>,
    /// Lignes « worktrees (n) » de la liste des projets (dépôt principal).
    pub worktree_groups: Vec<(PathBuf, Rect)>,
    /// Lignes « branches (n) » (dépôt principal) et lignes de branche (dépôt, branche).
    pub branch_groups: Vec<(PathBuf, Rect)>,
    pub branches: Vec<(PathBuf, String, Rect)>,
    /// Boutons de la fenêtre « basculer ce dossier ? ».
    pub switch_buttons: Vec<(SwitchChoice, Rect)>,
    pub add_project: Option<Rect>,
    pub collapse_sidebar: Option<Rect>,
    pub rail_items: Vec<(RailHit, Rect)>,
    pub card_titles: Vec<(Card, Rect)>,
    pub agents: Vec<(usize, Rect)>,
    pub git_tabs: Vec<(GitTab, Rect)>,
    pub changes: Vec<(usize, Rect)>,
    pub files_rows: Vec<(usize, Rect)>,
    pub md_rows: Vec<(usize, Rect)>,
    pub graph: Vec<(usize, Rect)>,
    pub projects_area: Rect,
    pub agents_area: Rect,
    pub changes_area: Rect,
    pub graph_area: Rect,
    pub commit_box: Option<Rect>,
    pub commit_button: Option<Rect>,
    pub doc_area: Option<Rect>,
    pub agent_log_area: Option<Rect>,
    pub text_views: Vec<TextView>,
    pub main_area: Rect,
    pub workspace_area: Rect,
    pub viewer_area: Option<Rect>,
    pub viewer_content: Option<Rect>,
    pub viewer_close: Option<Rect>,
    pub viewer_border: Option<Rect>,
    pub sidebar_area: Rect,
    pub sidebar_border: Option<Rect>,
    pub projects_border: Option<Rect>,
    pub graph_border: Option<Rect>,
    pub seps: Vec<Sep>,
    pub split_area: Rect,
    pub buttons: Vec<(Action, Rect)>,
    pub palette_items: Vec<(usize, Rect)>,
    pub modal_rect: Option<Rect>,
    pub context_menu_rect: Option<Rect>,
    pub context_menu_items: Vec<(usize, Rect)>,
    pub setup_items: Vec<(usize, Rect)>,
    pub setup_actions: Vec<(SetupAction, Rect)>,
    pub helix_buttons: Vec<(HelixButton, Rect)>,
    pub update_buttons: Vec<(UpdateButton, Rect)>,
    pub update_rect: Option<Rect>,
    pub nested_buttons: Vec<(nested::Choice, Rect)>,
    pub nested_remember: Option<Rect>,
    pub scroll_badges: Vec<(PaneId, Rect)>,
    pub search_bar: Option<Rect>,
}

pub struct App {
    tx: Sender<AppEvent>,
    pub projects: Vec<Project>,
    pub active: Option<usize>,
    pub panes: HashMap<PaneId, Pane>,
    pane_project: HashMap<PaneId, PathBuf>,
    next_pane: PaneId,
    pub focus: Focus,
    pub section: Section,
    pub git_tab: GitTab,
    /// Ligne sélectionnée de la liste des projets (indice dans `project_rows()`).
    pub sel_project: usize,
    pub sel_agent: usize,
    pub sel_change: usize,
    pub sel_file: usize,
    pub sel_file_path: Option<String>,
    pub sel_md: usize,
    pub sel_md_path: Option<String>,
    pub sel_commit: usize,
    pub agent_offset: usize,
    pub change_offset: usize,
    pub file_offset: usize,
    pub md_offset: usize,
    pub graph_offset: usize,
    pub modal: Modal,
    pub toast: Option<(String, bool, Instant)>,
    pub sidebar_collapsed: bool,
    pub collapsed_cards: HashSet<Card>,
    pub sidebar_width: u16,
    pub projects_height: Option<u16>,
    pub viewer_width: Option<u16>,
    pub all_branches: bool,
    pub busy: usize,
    /// Téléchargement de Helix en cours, et fichier à ouvrir dès qu'il est prêt (avec la
    /// largeur de la colonne d'aperçu quand l'éditeur doit prendre sa place).
    pub helix_dl: Option<HelixDownload>,
    /// Diffs côte à côte quand la place le permet (réglage `diff_side_by_side`, touche `v`).
    pub diff_split: bool,
    pending_editor_target: Option<(editor::Target, Option<u16>)>,
    pub ai_busy: bool,
    pub ai_available: bool,
    pub hit: HitMap,
    /// Branche (dépôt, nom) visée par le menu ouvert sur une ligne de branche.
    branch_menu_target: Option<(PathBuf, String)>,
    pub focused_window: bool,
    pub theme: Option<Theme>,
    pub graph_height: Option<u16>,
    drag: Option<Drag>,
    clipboard: Option<arboard::Clipboard>,
    last_selection: Option<String>,
    selecting: Option<PaneId>,
    /// Sélection dans l'aperçu, un diff ou un journal d'agent (les terminaux gardent la leur).
    pub text_selection: Option<TextSelection>,
    text_clicks: Clicks,
    last_click: Option<(PaneId, u16, u16, Instant, u8)>,
    hover_cell: Option<(PaneId, u16, u16)>,
    pub hover_link: Option<(PaneId, Point, Point)>,
    reported_focus: Option<PaneId>,
    pub wanted_cursor_style: SetCursorStyle,
    /// Panneau (et bouton) qui reçoit le glisser en cours, quand son programme suit la souris.
    mouse_target: Option<(PaneId, u8)>,
    settings: Settings,
    state: State,
    persist: bool,
    pub quit: bool,
    pub dirty: bool,
    /// Le terminal extérieur rapporte les touches en protocole kitty (voir `keys::encode`).
    pub enhanced_keys: bool,
    /// Dimensions d'une cellule en pixels (utilisées pour CSI 16t / TextAreaSizeRequest).
    pub cell_px: (u16, u16),
    /// Action demandée à la fenêtre native (boutons et menu de la fenêtre).
    #[cfg_attr(not(feature = "window"), allow(dead_code))]
    window_request: Option<WindowRequest>,
    /// Fenêtre native maximisée (choisit le symbole du bouton maximiser / restaurer).
    pub window_maximized: bool,
    last_others_poll: Instant,
    last_git_watch: Instant,
    /// Dernière empreinte (git_dir, mtime de git_dir, mtime de refs/heads) du projet actif.
    git_watch_state: Option<(PathBuf, Option<SystemTime>, Option<SystemTime>)>,
    agents_inflight: bool,
    last_agents_poll: Instant,
    last_agents_all_poll: Instant,
    last_agents_cleanup: Instant,
    last_agents_anim: Instant,
    /// Instant du dernier SIGTERM envoyé par cette instance, par clé d'agent (en mémoire seulement).
    stop_requests: HashMap<String, Instant>,
    last_files_poll: Instant,
    last_md_poll: Instant,
    last_viewer_check: Instant,
    last_cmd_watch: Instant,
    last_activity_frame: Instant,
    last_tab_click: Option<(usize, Instant)>,
    pub update: UpdateState,
    /// Demandes de sidetty lancés dans nos terminaux, en attente d'une fenêtre libre.
    nested_queue: VecDeque<(nested::Request, Option<UnixStream>)>,
}

impl App {
    pub fn new(tx: Sender<AppEvent>, args: Vec<PathBuf>, settings: Settings, config_warning: Option<String>) -> App {
        // Avant le premier terminal : ils reçoivent le chemin du socket dans `SIDETTY_IPC`.
        if !cfg!(test) {
            nested::listen(tx.clone(), |req, stream| AppEvent::NestedLaunch(req, Some(stream)));
        }
        let state = State::load();
        let ai_available = settings.commit_message_command.is_some() || git::claude_available();
        let agents_enabled = settings.agents;
        let retention = settings.agents_retention_days;
        let diff_split = settings.diff_side_by_side;
        let now = Instant::now();
        let mut app = App {
            tx,
            projects: Vec::new(),
            active: None,
            panes: HashMap::new(),
            pane_project: HashMap::new(),
            next_pane: 1,
            focus: Focus::Main,
            section: Section::Changes,
            git_tab: GitTab::Changes,
            sel_project: 0,
            sel_agent: 0,
            sel_change: 0,
            sel_file: 0,
            sel_file_path: None,
            sel_md: 0,
            sel_md_path: None,
            sel_commit: 0,
            agent_offset: 0,
            change_offset: 0,
            file_offset: 0,
            md_offset: 0,
            graph_offset: 0,
            modal: Modal::None,
            toast: config_warning.map(|msg| (msg, true, Instant::now())),
            sidebar_collapsed: state.sidebar_collapsed,
            collapsed_cards: state.collapsed_cards.iter().filter_map(|s| Card::from_str(s)).collect(),
            sidebar_width: state.sidebar_width.unwrap_or(42).clamp(24, 120),
            viewer_width: state.viewer_width,
            all_branches: state.graph_all_branches.unwrap_or(true),
            busy: 0,
            helix_dl: None,
            diff_split,
            pending_editor_target: None,
            ai_busy: false,
            ai_available,
            hit: HitMap::default(),
            branch_menu_target: None,
            focused_window: true,
            theme: state.theme.as_deref().and_then(themes::find),
            graph_height: state.graph_height,
            projects_height: state.projects_height,
            drag: None,
            clipboard: None,
            last_selection: None,
            selecting: None,
            text_selection: None,
            text_clicks: Clicks::default(),
            last_click: None,
            hover_cell: None,
            hover_link: None,
            reported_focus: None,
            wanted_cursor_style: SetCursorStyle::DefaultUserShape,
            mouse_target: None,
            settings,
            state: state.clone(),
            persist: true,
            quit: false,
            dirty: true,
            enhanced_keys: false,
            cell_px: (8, 16),
            window_request: None,
            window_maximized: false,
            last_others_poll: now,
            last_git_watch: now.checked_sub(Duration::from_secs(1)).unwrap_or(now),
            git_watch_state: None,
            agents_inflight: false,
            last_agents_poll: now.checked_sub(AGENTS_POLL_ACTIVE).unwrap_or(now),
            last_agents_all_poll: now.checked_sub(AGENTS_POLL_ALL).unwrap_or(now),
            last_agents_cleanup: now,
            last_agents_anim: now,
            stop_requests: HashMap::new(),
            last_files_poll: now.checked_sub(FILES_POLL_INTERVAL).unwrap_or(now),
            last_md_poll: now.checked_sub(FILES_POLL_INTERVAL).unwrap_or(now),
            last_viewer_check: now,
            last_cmd_watch: now,
            last_activity_frame: now,
            last_tab_click: None,
            update: UpdateState::default(),
            nested_queue: VecDeque::new(),
        };
        if agents_enabled {
            let dir = agents::agents_dir();
            thread::spawn(move || {
                agents::cleanup_agents(&dir, retention, util::now_secs());
            });
        }
        for path in &state.projects {
            if path.is_dir() {
                app.add_project(path, false);
            }
        }
        let mut target = state.active_project.clone();
        for arg in &args {
            if let Ok(path) = arg.canonicalize() {
                if path.is_dir() {
                    app.add_project(&path, false);
                    target = Some(path);
                }
            }
        }
        // Sans argument, le dossier courant devient le projet actif (comme `claude`
        // ou `code .`), sauf si on lance depuis le dossier personnel.
        if args.is_empty() {
            if let Ok(cwd) = std::env::current_dir() {
                if cwd != util::home_dir() || app.projects.is_empty() {
                    app.add_project(&cwd, false);
                    target = cwd.canonicalize().ok().or(Some(cwd));
                }
            }
        }
        let index = target.and_then(|t| app.projects.iter().position(|p| p.path == t)).unwrap_or(0);
        if !app.projects.is_empty() {
            app.activate(index);
        }
        if setup::should_run_setup_from_env(app.state.setup_done) {
            app.open_setup(true);
        }
        app.reported_focus = app.focused_pane();
        if !cfg!(test) {
            app.start_update_check();
        }
        app
    }

    // ------------------------------------------------------------------ //
    // Projets
    // ------------------------------------------------------------------ //

    /// Remplace la fenêtre modale en libérant proprement la précédente (aperçu de l'assistant,
    /// recherche en arrière-plan, surlignage de recherche, glisser/sélection souris en cours).
    fn set_modal(&mut self, next: Modal) {
        let prev = std::mem::replace(&mut self.modal, next);
        match prev {
            Modal::Message { input, .. } => {
                if let Some(project) = self.project_mut() {
                    project.draft = input.text;
                }
            }
            Modal::Setup(setup) => {
                let cancel = setup.cancel();
                i18n::init(cancel.restore_lang);
                self.theme = cancel.restore_theme_id.as_deref().and_then(themes::find);
            }
            Modal::ProjectSearch { cancel: Some(c), .. } => {
                c.store(true, Ordering::Relaxed);
            }
            Modal::Search { pane, .. } => {
                if let Some(p) = self.panes.get_mut(&pane) {
                    p.clear_search();
                }
            }
            _ => {}
        }
        if !matches!(self.modal, Modal::None) {
            self.drag = None;
            self.selecting = None;
            self.text_selection = None;
            self.mouse_target = None;
        }
    }

    pub fn project(&self) -> Option<&Project> {
        self.active.map(|i| &self.projects[i])
    }

    fn project_mut(&mut self) -> Option<&mut Project> {
        self.active.map(|i| &mut self.projects[i])
    }

    fn open_project_index(&self, id: ProjectId) -> Option<usize> {
        self.projects.iter().position(|p| p.id == id)
    }

    fn project_index(&self, path: &Path) -> Option<usize> {
        self.projects.iter().position(|p| p.path == path)
    }

    pub fn add_project(&mut self, path: &Path, activate: bool) {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let index = match self.project_index(&path) {
            Some(i) => i,
            None => {
                self.projects.push(Project::new(path));
                self.projects.len() - 1
            }
        };
        self.request_refresh(index, Duration::ZERO, false);
        if activate {
            self.activate(index);
        }
        self.save_state();
    }

    /// Ajoute un projet worktree juste après son dépôt principal et ses autres worktrees.
    /// Si `prefill` est fourni (réglage `worktree_prefill`), la commande est tapée sans Entrée
    /// dans le premier terminal nouvellement ouvert.
    pub fn add_worktree_project(&mut self, path: &Path, main_repo: Option<&Path>, prefill: Option<&str>, activate: bool) {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let main_canon = main_repo.map(|m| m.canonicalize().unwrap_or_else(|_| m.to_path_buf()));
        let (index, newly_added) = match self.project_index(&path) {
            Some(i) => {
                if self.projects[i].worktree_of.is_none() {
                    self.projects[i].worktree_of = main_canon;
                }
                (i, false)
            }
            None => {
                let pairs: Vec<(PathBuf, Option<PathBuf>)> =
                    self.projects.iter().map(|p| (p.path.clone(), p.worktree_of.clone())).collect();
                let insert_at = main_canon
                    .as_deref()
                    .map(|m| worktree::insert_index(&pairs, m))
                    .unwrap_or(self.projects.len());
                let mut proj = Project::new(path.clone());
                proj.worktree_of = main_canon;
                let selected = self.selected_project_row();
                self.projects.insert(insert_at, proj);
                if let Some(a) = self.active {
                    if a >= insert_at {
                        self.active = Some(a + 1);
                    }
                }
                let selected = selected.map(|row| match row {
                    ProjectRow::Project(i) if i >= insert_at => ProjectRow::Project(i + 1),
                    other => other,
                });
                self.restore_project_row(selected);
                (insert_at, true)
            }
        };
        self.request_refresh(index, Duration::ZERO, false);
        if activate {
            // Ouvert explicitement : il peut de nouveau être affiché automatiquement.
            self.state.hidden_worktrees.retain(|p| *p != path);
            self.activate(index);
            if newly_added {
                if let Some(cmd) = prefill.filter(|s| !s.is_empty()) {
                    if let Some(pane) = self.active_pane().and_then(|id| self.panes.get(&id)) {
                        pane.write(cmd.as_bytes().to_vec());
                    }
                }
            }
        }
        self.save_state();
    }

    pub fn activate(&mut self, index: usize) {
        if index >= self.projects.len() {
            return;
        }
        // Une activation externe (clic sur une notification, lancement imbriqué)
        // ne doit jamais transférer une action en attente à un autre dépôt.
        if self.active != Some(index) {
            if matches!(self.modal, Modal::Confirm { .. } | Modal::SwitchGuard { .. }
                | Modal::Branches { .. } | Modal::ContextMenu { .. } | Modal::RenameTab { .. } | Modal::Message { .. })
            {
                self.set_modal(Modal::None);
            }
        }
        self.active = Some(index);
        self.git_watch_state = None;
        // Worktree d'un groupe replié : on déplie le groupe pour le montrer.
        self.reveal_active_project();
        self.sel_project = self.project_rows().iter().position(|r| *r == ProjectRow::Project(index)).unwrap_or(0);
        self.sel_agent = 0;
        self.agent_offset = 0;
        self.sel_change = 0;
        self.change_offset = 0;
        self.sel_file = 0;
        self.file_offset = 0;
        self.sel_file_path = None;
        self.sel_md = 0;
        self.md_offset = 0;
        self.sel_md_path = None;
        self.sel_commit = 0;
        self.graph_offset = 0;
        if self.focus == Focus::Viewer && self.projects[index].viewer.is_none() {
            self.focus = Focus::Main;
        }
        if self.section == Section::Agents && !self.agents_panel_visible() {
            self.leave_hidden_agents_section();
        }
        let should_restore = self.should_restore_session(index);
        self.projects[index].session_initialized = true;
        self.projects[index].activity = Activity::None;
        if self.focused_window {
            self.projects[index].last_alert = None;
            util::withdraw_desktop_notification(&self.projects[index].path);
        }
        if self.projects[index].tabs.is_empty() {
            let restored = should_restore && self.restore_project_session(index);
            if !restored {
                let dir = self.projects[index].path.clone();
                self.new_tab_inner(Some(dir), false);
            }
        }
        self.clear_active_tab_done();
        self.request_refresh(index, Duration::ZERO, false);
        let name = self.projects[index].name.clone();
        let _ = ratatui::crossterm::execute!(std::io::stdout(), ratatui::crossterm::terminal::SetTitle(format!("{} — sidetty", util::one_line(&name))));
        self.reload_graph(false);
        match self.git_tab {
            GitTab::Files => self.refresh_files_tree(),
            GitTab::Markdown => self.refresh_markdown_list(),
            GitTab::Changes => {}
        }
        self.save_state();
        self.dirty = true;
    }

    /// Affiche sous `main` (dépôt principal ouvert) les worktrees créés hors de sidetty, et retire
    /// ceux qui ont disparu, s'ils n'ont aucun terminal ouvert et ne sont pas le projet actif.
    fn sync_discovered_worktrees(&mut self, main: &Path, found: &[PathBuf]) {
        self.state.hidden_worktrees.retain(|p| p.exists());
        let pairs: Vec<(PathBuf, Option<PathBuf>)> =
            self.projects.iter().map(|p| (p.path.clone(), p.worktree_of.clone())).collect();
        let (add, gone) = worktree::sync_worktrees(main, found, &pairs, &self.state.hidden_worktrees);
        for path in &add {
            self.add_worktree_project(path, Some(main), None, false);
        }
        let mut removed = false;
        for path in &gone {
            let Some(index) = self.project_index(path) else { continue };
            if Some(index) == self.active || self.pane_project.values().any(|p| p == path) {
                continue;
            }
            let selected = self.selected_project_row();
            util::withdraw_desktop_notification(path);
            self.projects.remove(index);
            self.state.sessions.remove(&path.to_string_lossy().into_owned());
            if let Some(a) = self.active {
                if a > index {
                    self.active = Some(a - 1);
                }
            }
            let selected = selected.and_then(|row| match row {
                ProjectRow::Project(i) if i == index => None,
                ProjectRow::Project(i) if i > index => Some(ProjectRow::Project(i - 1)),
                other => Some(other),
            });
            self.restore_project_row(selected);
            removed = true;
        }
        if removed {
            self.save_state();
        }
    }

    pub fn project_paths(&self) -> Vec<(&Path, Option<&Path>)> {
        self.projects.iter().map(|p| (p.path.as_path(), p.worktree_of.as_deref())).collect()
    }

    /// Lignes de la liste des projets (worktrees et branches regroupés sous leur dépôt).
    pub fn project_rows(&self) -> Vec<ProjectRow> {
        worktree::project_rows(
            &self.project_paths(),
            &self.state.expanded_worktrees,
            |i| self.projects[i].branches.as_deref().unwrap_or_default(),
            &self.state.expanded_branches,
        )
    }

    /// Branche locale `name` du dépôt ouvert `main`, si elle existe encore.
    fn local_branch(&self, main: &Path, name: &str) -> Option<(usize, LocalBranch)> {
        let index = self.project_index(main)?;
        let branch = self.projects[index].branches.as_ref()?.iter().find(|b| b.name == name)?.clone();
        Some((index, branch))
    }

    /// Déplie ou replie les branches de `main` dans la liste des projets.
    fn toggle_branch_group(&mut self, main: &Path) {
        let selected = self.selected_project_row();
        if let Some(pos) = self.state.expanded_branches.iter().position(|p| p == main) {
            self.state.expanded_branches.remove(pos);
        } else {
            self.state.expanded_branches.push(main.to_path_buf());
        }
        // La ligne de groupe garde la sélection ; une branche masquée la lui cède.
        let selected = match selected {
            Some(ProjectRow::Branch { main: m, .. }) if m == main => {
                Some(ProjectRow::Branches { main: main.to_path_buf(), count: 0, expanded: false })
            }
            other => other,
        };
        self.restore_project_row(selected);
        self.save_state();
        self.dirty = true;
    }

    /// Action d'une ligne de branche ; sans `action`, celle d'un clic (la première du menu) :
    /// ouvrir le dépôt, ouvrir le worktree de la branche, ou en créer un. Jamais une bascule.
    fn run_branch_action(&mut self, main: &Path, name: &str, action: Option<&str>) {
        let Some((index, branch)) = self.local_branch(main, name) else { return };
        let ids = branch_menu::entry_ids(branch.current, branch.worktree_path.is_some());
        let action = action.unwrap_or(ids[0]);
        if !ids.contains(&action) {
            return;
        }
        if self.active != Some(index) {
            self.activate(index);
        }
        match action {
            "open-project" => self.focus = Focus::Main,
            "open-worktree" => {
                if let Some(path) = branch.worktree_path {
                    self.open_or_activate_worktree(&path);
                }
            }
            "new-worktree" => self.open_new_worktree(Some(&branch.name), None),
            "switch" => self.request_switch(branch.name, SwitchKind::Local),
            _ => {}
        }
    }

    /// Menu d'une ligne de branche (clic droit, `Espace` ou `F10`) : active son dépôt, comme le menu
    /// d'un projet, puis propose les actions de la branche.
    pub fn open_branch_menu(&mut self, main: PathBuf, name: String, x: u16, y: u16) {
        let Some((index, branch)) = self.local_branch(&main, &name) else { return };
        if self.active != Some(index) {
            self.activate(index);
        }
        self.section = Section::Projects;
        let items: Vec<ContextEntry> = branch_menu::entry_ids(branch.current, branch.worktree_path.is_some())
            .into_iter()
            .map(|id| {
                let action = match id {
                    "open-project" => ContextAction::BranchOpenProject,
                    "open-worktree" => ContextAction::BranchOpenWorktree,
                    "new-worktree" => ContextAction::BranchNewWorktree,
                    _ => ContextAction::BranchSwitch,
                };
                ContextEntry::Item { label: branch_menu::label(id), shortcut: "", action, enabled: true }
            })
            .collect();
        self.branch_menu_target = Some((main, name));
        self.clear_hover_link();
        self.set_modal(Modal::ContextMenu { pane: None, x, y, link: None, items, selected: 0 });
        self.dirty = true;
    }

    /// Bascule le dossier du projet actif sur `name` (une branche distante, ou nouvelle, selon
    /// `kind`). Si un programme tourne dans un terminal de ce dossier de travail (ce projet ou un
    /// autre ouvert dans le même dépôt) ou qu'un agent y travaille, demande d'abord : ses fichiers
    /// changeraient sous lui et ses prochains commits iraient sur l'autre branche ; un worktree
    /// ouvre la branche dans un autre dossier sans rien déranger.
    fn request_switch(&mut self, name: String, kind: SwitchKind) {
        let Some(index) = self.active else { return };
        let folder = self.projects[index].name.clone();
        let same_tree = self.projects_on_same_worktree(index);
        let mut agent_keys: Vec<&str> = same_tree
            .iter()
            .flat_map(|&i| self.projects[i].agents.iter())
            .filter(|a| a.state.is_active())
            .map(|a| a.key.as_str())
            .collect();
        agent_keys.sort_unstable();
        agent_keys.dedup();
        let agents = agent_keys.len();
        let paths: Vec<&PathBuf> = same_tree.iter().map(|&i| &self.projects[i].path).collect();
        let mut running: Vec<String> = self
            .pane_project
            .iter()
            .filter(|(_, pp)| paths.contains(pp))
            .filter_map(|(id, _)| self.panes.get(id).and_then(|pane| pane.foreground_process()))
            .map(|name| git::display_ref(&name))
            .collect();
        running.sort();
        running.dedup();
        if running.is_empty() && agents == 0 {
            return self.switch_now(name, kind);
        }
        if agents > 0 {
            running.push(i18n::tr_n("{n} agent en cours", "{n} agents en cours", agents as u64, &[]));
        }
        let title = i18n::trf("Basculer {folder} sur {branch} ?", &[("folder", &git::display_ref(&folder)), ("branch", &git::display_ref(&name))]);
        let body = if kind == SwitchKind::Create {
            i18n::trf(
                "Ce dossier est en cours d'utilisation : {what}. La nouvelle branche part de la branche courante, mais les prochains commits de ces programmes iraient sur elle. Un worktree crée la branche dans un autre dossier sans rien déranger.",
                &[("what", &running.join(", "))],
            )
        } else {
            i18n::trf(
                "Ce dossier est en cours d'utilisation : {what}. Changer de branche remplace ses fichiers pendant que ces programmes travaillent, et leurs prochains commits iraient sur cette branche. Un worktree ouvre la branche dans un autre dossier sans rien déranger.",
                &[("what", &running.join(", "))],
            )
        };
        self.set_modal(Modal::SwitchGuard { branch: name, kind, title, body, selected: SwitchChoice::Worktree });
        self.dirty = true;
    }

    /// Projets ouverts dans le même dossier de travail que le projet `index` (lui compris) : la
    /// racine du dépôt et ses sous-dossiers, pas ses worktrees, qui ont leurs propres fichiers.
    fn projects_on_same_worktree(&self, index: usize) -> Vec<usize> {
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let Some(root) = self.projects[index].repo.as_ref().map(|r| canon(&r.root)) else { return vec![index] };
        (0..self.projects.len())
            .filter(|&i| i == index || self.projects[i].repo.as_ref().is_some_and(|r| canon(&r.root) == root))
            .collect()
    }

    fn switch_now(&mut self, name: String, kind: SwitchKind) {
        let shown = git::display_ref(&name);
        if kind == SwitchKind::Create {
            let msg = i18n::trf("Branche « {name} » créée", &[("name", &shown)]);
            let desc = i18n::trf("Créer la branche {name}", &[("name", &shown)]);
            self.git_op(&desc, Some(msg), false, move |r| r.create_branch(&name));
            return;
        }
        let desc = i18n::trf("Basculer sur {name}", &[("name", &shown)]);
        let success = Some(i18n::trf("Sur {name}", &[("name", &shown)]));
        if kind == SwitchKind::Remote {
            self.git_op(&desc, success, false, move |r| r.switch_remote(&name));
        } else {
            self.git_op(&desc, success, false, move |r| r.switch(&name));
        }
    }

    fn confirm_switch(&mut self, branch: String, kind: SwitchKind, choice: SwitchChoice) {
        match choice {
            SwitchChoice::Switch => self.switch_now(branch, kind),
            SwitchChoice::Worktree => self.open_new_worktree(Some(&branch), None),
            SwitchChoice::Cancel => {}
        }
        self.dirty = true;
    }

    /// Déplie le groupe de worktrees qui cache le projet actif, s'il y en a un.
    fn reveal_active_project(&mut self) {
        let Some(index) = self.active else { return };
        if self.project_rows().contains(&ProjectRow::Project(index)) {
            return;
        }
        if let Some(main) = self.projects[index].worktree_of.clone() {
            if !self.state.expanded_worktrees.contains(&main) {
                self.state.expanded_worktrees.push(main);
            }
        }
    }

    fn selected_project_row(&self) -> Option<ProjectRow> {
        self.project_rows().get(self.sel_project).cloned()
    }

    /// Resélectionne `row` après un changement de la liste (ou la ligne la plus proche).
    fn restore_project_row(&mut self, row: Option<ProjectRow>) {
        let rows = self.project_rows();
        let key = |r: &ProjectRow| match r {
            ProjectRow::Project(i) => (0, *i, None, None),
            ProjectRow::Worktrees { main, .. } => (1, 0, Some(main.clone()), None),
            ProjectRow::Branches { main, .. } => (2, 0, Some(main.clone()), None),
            ProjectRow::Branch { main, name } => (3, 0, Some(main.clone()), Some(name.clone())),
        };
        let found = row
            .and_then(|row| rows.iter().position(|r| key(r) == key(&row)))
            .or_else(|| self.active.and_then(|a| rows.iter().position(|r| *r == ProjectRow::Project(a))));
        self.sel_project = found.unwrap_or(self.sel_project).min(rows.len().saturating_sub(1));
    }

    /// Déplie ou replie les worktrees de `main` dans la liste des projets.
    fn toggle_worktree_group(&mut self, main: &Path) {
        let selected = self.selected_project_row();
        if let Some(pos) = self.state.expanded_worktrees.iter().position(|p| p == main) {
            self.state.expanded_worktrees.remove(pos);
        } else {
            self.state.expanded_worktrees.push(main.to_path_buf());
        }
        // La ligne de groupe garde la sélection ; un worktree masqué la lui cède.
        let selected = match selected {
            Some(ProjectRow::Project(i)) if !self.project_rows().contains(&ProjectRow::Project(i)) => {
                Some(ProjectRow::Worktrees { main: main.to_path_buf(), count: 0, expanded: false })
            }
            other => other,
        };
        self.restore_project_row(selected);
        self.save_state();
        self.dirty = true;
    }

    fn remove_project(&mut self, path: &Path) {
        let Some(index) = self.project_index(path) else { return };
        // Un worktree retiré à la main n'est plus réaffiché automatiquement.
        if self.projects[index].worktree_of.is_some() && path.exists() {
            let path = path.to_path_buf();
            if !self.state.hidden_worktrees.contains(&path) {
                self.state.hidden_worktrees.push(path);
            }
        }
        let ids: Vec<PaneId> = self.pane_project.iter().filter(|(_, p)| p.as_path() == path).map(|(id, _)| *id).collect();
        for id in ids {
            if matches!(self.modal, Modal::Search { pane, .. } if pane == id) {
                self.modal = Modal::None;
            }
            self.pane_project.remove(&id);
            self.panes.remove(&id);
            self.forget_pane_ui(id);
        }
        util::withdraw_desktop_notification(path);
        self.projects.remove(index);
        self.state.sessions.remove(&path.to_string_lossy().into_owned());
        if let Some(active) = self.active.filter(|&i| i != index) {
            // Retrait en arrière-plan : conserver l'onglet, les défilements et
            // l'éditeur du projet actif, même si son indice vient de changer.
            self.active = Some(active - usize::from(active > index));
            self.restore_project_row(None);
        } else {
            self.active = None;
            self.sel_project = 0;
            if !self.projects.is_empty() {
                self.activate(index.min(self.projects.len() - 1));
            }
        }
        self.dirty = true;
        self.save_state();
    }

    fn save_state(&mut self) {
        self.snapshot_sessions();
        self.state.projects = self.projects.iter().map(|p| p.path.clone()).collect();
        self.state.active_project = self.project().map(|p| p.path.clone());
        self.state.sidebar_collapsed = self.sidebar_collapsed;
        self.state.collapsed_cards = Card::ALL
            .iter()
            .filter(|c| self.collapsed_cards.contains(c))
            .map(|c| c.as_str().to_string())
            .collect();
        self.state.sidebar_width = Some(self.sidebar_width);
        self.state.graph_all_branches = Some(self.all_branches);
        self.state.theme = self.theme.as_ref().map(|t| t.id.clone());
        self.state.graph_height = self.graph_height;
        self.state.projects_height = self.projects_height;
        self.state.viewer_width = self.viewer_width;
        if self.persist {
            self.state.save();
        }
    }

    /// Met à jour `state.sessions` pour tous les projets déjà activés pendant cette exécution
    /// (laisse intactes les sessions mémorisées des projets jamais ouverts).
    fn snapshot_sessions(&mut self) {
        for project in &self.projects {
            if !project.session_initialized {
                continue;
            }
            let key = project.path.to_string_lossy().into_owned();
            let mut tabs = Vec::new();
            let mut active_term = 0usize;
            for (i, tab) in project.tabs.iter().enumerate() {
                if let Tab::Term { root, active, zoomed, name, .. } = tab {
                    // L'éditeur ouvert à la place de l'aperçu n'est pas gardé pour la prochaine fois.
                    let mut root = root.clone();
                    if let Some(editor) = project.preview_editor.filter(|id| root.panes().contains(id)) {
                        if !root.remove(editor) {
                            continue;
                        }
                    }
                    let root = &root;
                    if i == project.active_tab {
                        active_term = tabs.len();
                    }
                    let leaves = root.panes();
                    let active_pane = leaves.iter().position(|id| id == active).unwrap_or(0);
                    let snap_root = state::snapshot_node(root, &|id| {
                        self.panes
                            .get(&id)
                            .map(|p| (p.current_dir(), p.foreground_process()))
                            .unwrap_or_else(|| (project.path.clone(), None))
                    });
                    tabs.push(SessionTab {
                        name: name.clone(),
                        root: snap_root,
                        active_pane,
                        zoomed: *zoomed && leaves.len() > 1,
                    });
                }
            }
            if tabs.is_empty() {
                self.state.sessions.remove(&key);
            } else {
                let active_tab = active_term.min(tabs.len().saturating_sub(1));
                self.state.sessions.insert(key, Session { tabs, active_tab });
            }
        }
    }

    /// Vrai si le projet `index` doit restaurer sa session (première activation, réglage actif).
    fn should_restore_session(&self, index: usize) -> bool {
        self.settings.restore_session
            && self.projects.get(index).is_some_and(|p| !p.session_initialized && p.tabs.is_empty())
    }

    /// Restaure les onglets terminaux et divisions mémorisés pour le projet `index`.
    fn restore_project_session(&mut self, index: usize) -> bool {
        if !self.settings.restore_session {
            return false;
        }
        let project_path = self.projects[index].path.clone();
        let key = project_path.to_string_lossy().into_owned();
        let Some(session) = self.state.sessions.get(&key).cloned() else {
            return false;
        };
        if session.tabs.is_empty() {
            return false;
        }
        let size = self.content_size();
        let mut rebuilt_tabs = Vec::new();
        for stab in &session.tabs {
            let built = state::rebuild_node(&stab.root, &mut |cwd, program| {
                let dir = if cwd.is_dir() { cwd } else { project_path.as_path() };
                let id = self.spawn_pane(&project_path, dir, size)?;
                if let Some(cmd) = state::initial_command_for_program(program) {
                    if let Some(pane) = self.panes.get(&id) {
                        pane.write(cmd.as_bytes());
                    }
                }
                Some(id)
            });
            if let Some((root, leaves)) = built {
                let active = leaves.get(stab.active_pane).copied().unwrap_or(leaves[0]);
                let zoomed = stab.zoomed && leaves.len() > 1;
                let name = stab.name.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
                rebuilt_tabs.push(Tab::Term { root, active, zoomed, done: false, name });
            }
        }
        if rebuilt_tabs.is_empty() {
            return false;
        }
        let active_tab = session.active_tab.min(rebuilt_tabs.len() - 1);
        let project = &mut self.projects[index];
        project.tabs = rebuilt_tabs;
        project.active_tab = active_tab;
        self.focus = Focus::Main;
        self.dirty = true;
        true
    }

    pub fn set_sidebar_collapsed(&mut self, collapsed: bool) {
        if self.sidebar_collapsed == collapsed {
            return;
        }
        self.sidebar_collapsed = collapsed;
        if collapsed && self.focus == Focus::Sidebar {
            self.focus = Focus::Main;
        }
        self.save_state();
        self.dirty = true;
    }

    pub fn toggle_card(&mut self, card: Card) {
        if !self.collapsed_cards.remove(&card) {
            self.collapsed_cards.insert(card);
            if self.focus == Focus::Sidebar && Card::from_section(self.section) == card {
                if let Some(next) = next_section(self.section, self.agents_panel_visible(), &self.collapsed_cards, true) {
                    self.section = next;
                } else {
                    self.focus = Focus::Main;
                }
            }
        }
        self.save_state();
        self.dirty = true;
    }

    pub fn expand_card(&mut self, card: Card) {
        if self.collapsed_cards.remove(&card) {
            self.save_state();
            self.dirty = true;
        }
    }

    fn leave_hidden_agents_section(&mut self) {
        if let Some(next) = next_section(Section::Agents, false, &self.collapsed_cards, true) {
            self.section = next;
        } else {
            self.section = Section::Changes;
            if self.focus == Focus::Sidebar {
                self.focus = Focus::Main;
            }
        }
    }

    // ------------------------------------------------------------------ //
    // Terminaux
    // ------------------------------------------------------------------ //

    fn spawn_pane(&mut self, project: &Path, cwd: &Path, size: Size) -> Option<PaneId> {
        let id = self.next_pane;
        self.next_pane += 1;
        match Pane::spawn(
            id,
            project,
            cwd,
            size,
            self.tx.clone(),
            self.settings.shell.clone(),
            self.settings.scrollback,
            self.settings.agents,
        ) {
            Ok(pane) => {
                self.panes.insert(id, pane);
                self.pane_project.insert(id, project.to_path_buf());
                Some(id)
            }
            Err(e) => {
                self.error(i18n::tr("Terminal"), &i18n::trf("Impossible de lancer le shell : {err}", &[("err", &e.to_string())]));
                None
            }
        }
    }

    fn content_size(&self) -> Size {
        let area = self.hit.main_area;
        let (w, h) = if area.width > 2 { (area.width, area.height.saturating_sub(1)) } else { (100, 30) };
        Size { cols: w.max(10) as usize, lines: h.max(3) as usize }
    }

    pub fn new_tab(&mut self, cwd: Option<PathBuf>) {
        self.new_tab_inner(cwd, true);
    }

    fn new_tab_inner(&mut self, cwd: Option<PathBuf>, save: bool) -> Option<PaneId> {
        self.new_tab_named(cwd, None, save)
    }

    fn new_tab_named(&mut self, cwd: Option<PathBuf>, name: Option<String>, save: bool) -> Option<PaneId> {
        let index = self.active?;
        let project_path = self.projects[index].path.clone();
        let cwd = cwd.unwrap_or_else(|| project_path.clone());
        let size = self.content_size();
        let spawned = self.spawn_pane(&project_path, &cwd, size);
        if let Some(id) = spawned {
            let project = &mut self.projects[index];
            project.tabs.push(Tab::Term { root: Node::Leaf(id), active: id, zoomed: false, done: false, name });
            project.active_tab = project.tabs.len() - 1;
            self.focus = Focus::Main;
            if save {
                self.save_state();
            }
        }
        self.dirty = true;
        spawned
    }

    /// Lance `line` (tapée puis Entrée) dans un shell neuf du projet actif, dans une division
    /// à droite du terminal actif ou dans un nouvel onglet. On retombe dans le shell à la fin.
    fn spawn_program(&mut self, placement: Placement, name: Option<String>, line: &str) -> Option<PaneId> {
        let project_path = self.project()?.path.clone();
        let id = match (placement, self.active_pane()) {
            (Placement::Split, Some(_)) => self.split_from(Dir::Horizontal, Some(project_path)),
            _ => self.new_tab_named(Some(project_path), name, true),
        }?;
        if let Some(pane) = self.panes.get(&id) {
            pane.write(format!("{line}\r").into_bytes());
        }
        Some(id)
    }

    pub fn active_pane(&self) -> Option<PaneId> {
        let project = self.project()?;
        match project.tabs.get(project.active_tab)? {
            Tab::Term { active, .. } => Some(*active),
            Tab::Doc { .. } | Tab::Agent { .. } => None,
        }
    }

    /// Panneau qui a effectivement le focus clavier (fenêtre active, sans modale,
    /// focus sur la zone principale et onglet terminal actif).
    pub fn focused_pane(&self) -> Option<PaneId> {
        if !self.focused_window || !matches!(self.modal, Modal::None) || self.focus != Focus::Main {
            return None;
        }
        self.active_pane()
    }

    /// Envoie CSI O / CSI I aux panneaux qui ont activé le suivi du focus (`FOCUS_IN_OUT`).
    pub fn sync_pane_focus(&mut self) {
        let current = self.focused_pane();
        if current == self.reported_focus {
            return;
        }
        if let Some(old_id) = self.reported_focus {
            if let Some(pane) = self.panes.get(&old_id) {
                if pane.mode().contains(TermMode::FOCUS_IN_OUT) {
                    pane.write(&b"\x1b[O"[..]);
                }
            }
        }
        if let Some(new_id) = current {
            if let Some(pane) = self.panes.get(&new_id) {
                if pane.mode().contains(TermMode::FOCUS_IN_OUT) {
                    pane.write(&b"\x1b[I"[..]);
                }
            }
        }
        self.reported_focus = current;
    }

    pub fn cursor_style(&self) -> SetCursorStyle {
        self.wanted_cursor_style
    }

    /// Titre de la fenêtre native (« Sidetty — projet » ou « Sidetty »).
    #[cfg(feature = "window")]
    pub fn window_title(&self) -> String {
        match self.project() {
            Some(p) => format!("Sidetty — {}", p.name),
            None => "Sidetty".into(),
        }
    }

    /// Copie la sélection du panneau actif (pour Ctrl+Maj+C en mode fenêtre).
    #[cfg(feature = "window")]
    pub fn copy_active_selection(&mut self) -> bool {
        let Some(id) = self.active_pane() else { return false };
        let Some(text) = self.panes.get(&id).and_then(|p| p.selected_text()) else {
            return false;
        };
        self.copy_selection(text);
        self.dirty = true;
        true
    }

    /// Lit le presse-papiers du bureau (pour Ctrl+Maj+V / Maj+Inser en mode fenêtre).
    #[cfg(feature = "window")]
    pub fn read_clipboard_text(&mut self) -> Option<String> {
        util::read_clipboard(&mut self.clipboard)
    }

    /// Géométrie de fenêtre sauvegardée dans `tui-state.json`.
    #[cfg(feature = "window")]
    pub fn window_geometry(&self) -> (Option<(u32, u32)>, Option<bool>, Option<f32>) {
        (self.state.window_size, self.state.window_maximized, self.state.font_scale)
    }

    /// Met à jour la géométrie de fenêtre mémorisée (écrite au prochain `save_state` / `shutdown`).
    #[cfg(feature = "window")]
    pub fn set_window_geometry(&mut self, size: Option<(u32, u32)>, maximized: Option<bool>, font_scale: Option<f32>) {
        if size.is_some() {
            self.state.window_size = size;
        }
        if maximized.is_some() {
            self.state.window_maximized = maximized;
        }
        if font_scale.is_some() {
            self.state.font_scale = font_scale;
        }
    }

    #[cfg(feature = "window")]
    pub fn take_window_request(&mut self) -> Option<WindowRequest> {
        self.window_request.take()
    }

    fn request_window(&mut self, request: WindowRequest) {
        self.window_request = Some(request);
        self.dirty = true;
    }

    /// Menu de la fenêtre au clic droit sur un espace vide, quand le bureau ne fournit pas le
    /// sien (X11) : réduire, maximiser ou restaurer, plein écran.
    #[cfg(feature = "window")]
    pub fn open_window_menu(&mut self, x: u16, y: u16) {
        let maximize = if self.window_maximized { i18n::tr("Restaurer") } else { i18n::tr("Maximiser") };
        let items = vec![
            ContextEntry::Item { label: i18n::tr("Réduire"), shortcut: "", action: ContextAction::WindowMinimize, enabled: true },
            ContextEntry::Item { label: maximize, shortcut: "", action: ContextAction::WindowMaximize, enabled: true },
            ContextEntry::Item { label: i18n::tr("Plein écran"), shortcut: "F11", action: ContextAction::WindowFullscreen, enabled: true },
        ];
        self.clear_hover_link();
        self.set_modal(Modal::ContextMenu { pane: None, x, y, link: None, items, selected: 0 });
        self.dirty = true;
    }

    /// Vrai si `(col, row)` est une zone vide permettant de déplacer la fenêtre borderless :
    /// espace libre de la barre d'onglets (ligne 0) ou barre d'état en bas.
    #[cfg(feature = "window")]
    pub fn is_window_drag_cell(&self, col: u16, row: u16, total_rows: u16) -> bool {
        if !matches!(self.modal, Modal::None) || self.drag.is_some() || self.selecting.is_some() {
            return false;
        }
        if total_rows > 1 && row + 1 == total_rows {
            return true;
        }
        if row != 0 {
            return false;
        }
        let ws = self.hit.workspace_area;
        if col < ws.x || col >= ws.right() {
            return false;
        }
        let inside = |r: &Rect| col >= r.x && col < r.x + r.width && row >= r.y && row < r.y + r.height;
        if self.hit.sidebar_border.is_some_and(|r| inside(&r))
            || self.hit.viewer_border.is_some_and(|r| inside(&r))
            || self.hit.viewer_close.is_some_and(|r| inside(&r))
            || self.hit.new_tab.is_some_and(|r| inside(&r))
            || self.hit.tabs.iter().any(|(_, r)| inside(r))
            || self.hit.tab_close.iter().any(|(_, r)| inside(r))
            || self.hit.buttons.iter().any(|(_, r)| inside(r))
        {
            return false;
        }
        // Exclut la colonne d'aperçu si ouverte (son en-tête est sur la ligne 0).
        if self.hit.viewer_area.is_some_and(|r| inside(&r)) {
            return false;
        }
        true
    }

    fn forget_pane_ui(&mut self, id: PaneId) {
        if self.selecting == Some(id) {
            self.selecting = None;
        }
        if self.mouse_target.is_some_and(|(pid, _)| pid == id) {
            self.mouse_target = None;
        }
        if self.last_click.is_some_and(|(pid, ..)| pid == id) {
            self.last_click = None;
        }
        if self.hover_cell.is_some_and(|(pid, _, _)| pid == id) {
            self.hover_cell = None;
        }
        if self.hover_link.is_some_and(|(pid, _, _)| pid == id) {
            self.hover_link = None;
        }
        if matches!(self.modal, Modal::Hints { pane, .. } if pane == id) {
            self.modal = Modal::None;
        }
    }

    fn split(&mut self, dir: Dir) {
        self.split_from(dir, None);
    }

    /// Divise le terminal actif ; le nouveau shell part de `cwd`, sinon du dossier courant
    /// du terminal divisé.
    fn split_from(&mut self, dir: Dir, cwd: Option<PathBuf>) -> Option<PaneId> {
        let index = self.active?;
        let Some(target) = self.active_pane() else {
            return self.new_tab_inner(cwd, true);
        };
        let (cwd, mut size) = match self.panes.get(&target) {
            Some(p) => (cwd.unwrap_or_else(|| p.current_dir()), p.size),
            None => return None,
        };
        match dir {
            Dir::Horizontal => size.cols = (size.cols / 2).max(10),
            Dir::Vertical => size.lines = (size.lines / 2).max(3),
        }
        let project_path = self.projects[index].path.clone();
        let spawned = self.spawn_pane(&project_path, &cwd, size);
        if let Some(id) = spawned {
            let project = &mut self.projects[index];
            if let Some(Tab::Term { root, active, zoomed, .. }) = project.tabs.get_mut(project.active_tab) {
                root.split(target, id, dir);
                *active = id;
                *zoomed = false;
            }
            self.save_state();
        }
        self.focus = Focus::Main;
        self.dirty = true;
        spawned
    }

    /// Affiche le terminal `id` du projet actif (onglet, sortie du plein écran d'un autre
    /// panneau) et lui donne le focus. Faux s'il n'est pas dans le projet actif.
    fn reveal_pane(&mut self, id: PaneId) -> bool {
        let Some(project) = self.project_mut() else { return false };
        let Some(tab_idx) = project.tabs.iter().position(|t| matches!(t, Tab::Term { root, .. } if root.panes().contains(&id))) else {
            return false;
        };
        project.active_tab = tab_idx;
        if let Some(Tab::Term { active, zoomed, .. }) = project.tabs.get_mut(tab_idx) {
            if *zoomed && *active != id {
                *zoomed = false;
            }
            *active = id;
        }
        self.focus = Focus::Main;
        self.dirty = true;
        true
    }

    /// Vrai si ce raccourci `Alt+Maj` doit aller au programme du terminal actif plutôt qu'à
    /// sidetty (Helix se sert d'`Alt-U` et d'`Alt-C`).
    fn shortcut_belongs_to_program(&self, key: &KeyEvent) -> bool {
        let KeyCode::Char(c) = key.code else { return false };
        if self.focus != Focus::Main {
            return false;
        }
        let Some(pane) = self.active_pane().and_then(|id| self.panes.get(&id)) else { return false };
        editor::passthrough_keys(pane.foreground_cached().as_deref()).contains(c.to_ascii_uppercase())
    }

    /// Coloration syntaxique de l'aperçu (réglage `syntax_highlight`).
    pub fn syntax_highlight(&self) -> bool {
        self.settings.syntax_highlight
    }

    /// Installe Helix : sidetty le télécharge (réglage `helix_download`, par défaut), sinon un
    /// onglet s'ouvre avec la commande d'installation du système. `missing` : on y arrive parce
    /// qu'aucun éditeur n'a été trouvé.
    pub fn open_helix_install(&mut self, missing: bool) {
        if self.settings.helix_download && editor::helix_asset(std::env::consts::ARCH).is_some() {
            self.start_helix_download(missing);
        } else {
            self.open_helix_install_terminal(missing);
        }
    }

    /// Télécharge Helix hors du fil de l'interface (archive officielle, empreinte vérifiée), dans
    /// une fenêtre qui montre la progression ; `AppEvent::HelixDownloaded` annonce la fin.
    fn start_helix_download(&mut self, missing: bool) {
        if let Some(dl) = &self.helix_dl {
            if dl.error.is_none() {
                self.set_modal(Modal::HelixDownload);
                return;
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        static NEXT_DL_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let dl_id = NEXT_DL_ID.fetch_add(1, Ordering::Relaxed);
        let total = editor::helix_asset(std::env::consts::ARCH).map(|a| a.2).unwrap_or(0);
        self.helix_dl = Some(HelixDownload {
            id: dl_id,
            progress: editor::HelixProgress::Download { done: 0, total },
            error: None,
            cancel: cancel.clone(),
            missing,
            opens_file: self.pending_editor_target.is_some(),
        });
        self.set_modal(Modal::HelixDownload);
        self.dirty = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let report = move |p: editor::HelixProgress| {
                let _ = progress_tx.send(AppEvent::HelixProgress(dl_id, p));
            };
            let result = editor::download_helix(std::env::consts::ARCH, &report, &cancel);
            let _ = tx.send(AppEvent::HelixDownloaded(dl_id, result));
        });
    }

    /// Bouton (ou touche) de la fenêtre de téléchargement de Helix.
    fn helix_button(&mut self, button: HelixButton) {
        match button {
            HelixButton::Hide => self.modal = Modal::None,
            HelixButton::Cancel => {
                if let Some(dl) = self.helix_dl.take() {
                    dl.cancel.store(true, Ordering::Relaxed);
                }
                self.pending_editor_target = None;
                self.modal = Modal::None;
                self.toast(i18n::tr("Téléchargement de Helix annulé."));
            }
            HelixButton::Retry => {
                let missing = self.helix_dl.as_ref().is_some_and(|d| d.missing);
                self.helix_dl = None;
                self.start_helix_download(missing);
            }
            HelixButton::Close => {
                self.helix_dl = None;
                self.pending_editor_target = None;
                self.modal = Modal::None;
            }
        }
        self.dirty = true;
    }

    /// Onglet « Installer Helix » avec la commande d'installation du système déjà tapée (sans
    /// Entrée), quand sidetty ne télécharge pas Helix lui-même (`helix_download = false`).
    fn open_helix_install_terminal(&mut self, missing: bool) {
        self.pending_editor_target = None;
        let Some(cmd) = editor::helix_install_hint(editor::distro_from_system().as_deref()) else {
            self.toast_error(i18n::tr("Helix n'est pas installé : voir https://docs.helix-editor.com/install.html"));
            return;
        };
        if self.active.is_none() {
            self.toast(i18n::trf("Pour installer Helix, lance dans un terminal : {cmd}", &[("cmd", cmd)]));
            return;
        }
        let Some(id) = self.new_tab_named(None, Some(i18n::tr("Installer Helix").to_string()), false) else { return };
        if let Some(pane) = self.panes.get(&id) {
            pane.write(cmd.as_bytes().to_vec());
        }
        self.toast(if missing {
            i18n::tr("Aucun éditeur trouvé : appuie sur Entrée dans ce terminal pour installer Helix (ton mot de passe sera demandé).")
        } else {
            i18n::tr("Appuie sur Entrée dans ce terminal pour installer Helix (ton mot de passe sera demandé).")
        });
    }

    /// Ouvre `target` dans l'éditeur : dans celui déjà lancé par sidetty s'il y tourne encore,
    /// sinon à la place de l'aperçu s'il est ouvert, sinon dans un shell neuf (division ou onglet,
    /// selon `editor_placement`).
    pub fn open_in_editor(&mut self, target: editor::Target) {
        let preview = self.project().and_then(|p| p.viewer.as_ref()).map(|_| self.hit.viewer_area.map(|r| r.width + 1).unwrap_or(40));
        self.open_in_editor_from(target, preview);
    }

    /// `open_in_editor`, avec `preview` = largeur de la colonne d'aperçu quand on ouvre le
    /// fichier affiché : l'éditeur prend alors la place de l'aperçu.
    fn open_in_editor_from(&mut self, target: editor::Target, preview: Option<u16>) {
        let Some(index) = self.active else { return };
        let Some(argv) = editor::resolve_from_env(self.settings.editor.as_deref()) else {
            // Aucun éditeur trouvé : on installe Helix, puis on ouvre le fichier.
            self.pending_editor_target = Some((target, preview));
            self.open_helix_install(true);
            return;
        };
        if !editor::in_path(&argv[0]) {
            let program = Path::new(&argv[0]).file_name().and_then(|n| n.to_str()).unwrap_or("");
            if matches!(program, "hx" | "helix") {
                self.pending_editor_target = Some((target, preview));
                self.open_helix_install(true);
            } else {
                self.toast_error(i18n::trf("Éditeur introuvable : {name}", &[("name", &argv[0])]));
            }
            return;
        }
        if !Path::new(&target.file).exists() {
            self.toast(i18n::trf("Fichier introuvable dans le projet : {path}", &[("path", &target.file)]));
            return;
        }
        if self.settings.editor_reuse {
            if let Some(id) = self.projects[index].editor_pane {
                if self.reuse_editor(index, id, &argv, &target, preview) {
                    return;
                }
            }
        }
        let configured = editor::with_nano_multibuffer(
            editor::apply_nano_defaults(editor::apply_helix_theme(argv)),
            self.settings.editor_reuse,
        );
        let line = editor::shell_line(&editor::build_argv(&configured, &target));
        if let Some(width) = preview {
            if self.spawn_editor_in_preview(&line, width) {
                return;
            }
        }
        if let Some(id) = self.spawn_program(self.settings.editor_placement, None, &line) {
            if let Some(project) = self.project_mut() {
                project.editor_pane = Some(id);
            }
        }
    }

    /// Ouvre `target` dans l'éditeur qui tourne déjà dans le terminal `id` (Helix, Vim, ou
    /// `nano -F`). Renvoie false si ce n'est pas possible : il faut alors lancer un nouvel éditeur.
    fn reuse_editor(&mut self, index: usize, id: PaneId, argv: &[String], target: &editor::Target, preview: Option<u16>) -> bool {
        let Some(pane) = self.panes.get(&id) else { return false };
        if !pane.foreground_process().is_some_and(|fg| editor::process_names(argv).contains(&fg.as_str())) {
            return false;
        }
        let steps = if let Some(cmd) = editor::reuse_command(argv, target) {
            // Échap et `:` envoyés d'un bloc seraient lus comme Alt+: par l'éditeur.
            let esc = if pane.mode().contains(TermMode::DISAMBIGUATE_ESC_CODES) { b"\x1b[27u".to_vec() } else { b"\x1b".to_vec() };
            vec![esc, format!("{cmd}\r").into_bytes()]
        } else {
            // nano : seulement s'il tourne vraiment avec -F (sinon Ctrl+R insérerait le fichier
            // dans le texte en cours), et sans rouvrir le fichier que sa barre de titre affiche.
            if Path::new(&target.file).is_dir() || !pane.foreground_argv().is_some_and(|a| editor::has_nano_multibuffer(&a)) {
                return false;
            }
            let same_file = editor::nano_title_shows(&pane.screen_top_text(), &target.file);
            match editor::nano_reuse_steps(argv, target, same_file) {
                Some(steps) => steps,
                None => return false,
            }
        };
        if !self.reveal_pane(id) {
            return false;
        }
        let mut steps = steps.into_iter();
        if let (Some(first), Some(pane)) = (steps.next(), self.panes.get(&id)) {
            pane.write(first);
        }
        let rest: Vec<Vec<u8>> = steps.collect();
        if !rest.is_empty() {
            let tx = self.tx.clone();
            thread::spawn(move || {
                for (i, payload) in rest.into_iter().enumerate() {
                    thread::sleep(if i == 0 { EDITOR_ESC_DELAY } else { Duration::from_millis(80) });
                    let _ = tx.send(AppEvent::PaneWrite(id, payload));
                }
            });
        }
        if preview.is_some() && self.projects[index].preview_editor == Some(id) {
            // L'éditeur réutilisé remplace déjà l'aperçu : celui affiché se range (il reviendra
            // à la fermeture de l'éditeur).
            if let Some(viewer) = self.projects[index].viewer.take() {
                self.projects[index].viewer_stash = Some(viewer);
            }
            if self.focus == Focus::Viewer {
                self.focus = Focus::Main;
            }
            self.dirty = true;
        }
        true
    }

    /// Lance l'éditeur à la place de la colonne d'aperçu : l'aperçu se ferme et un terminal de
    /// la même largeur s'ajoute à droite de l'onglet (ou s'ouvre en onglet temporaire si l'onglet
    /// actif n'est pas un onglet de terminaux). `exec` remplace son shell par l'éditeur : quand on
    /// le quitte, le terminal se ferme et l'aperçu revient (voir `close_pane`).
    fn spawn_editor_in_preview(&mut self, line: &str, width: u16) -> bool {
        let Some(index) = self.active else { return false };
        if self.projects[index].viewer.is_none() {
            return false;
        }
        let (id, prev_tab) = if self.active_pane().is_some() {
            let main = self.hit.main_area;
            let size = Size { cols: width.saturating_sub(1).max(10) as usize, lines: main.height.saturating_sub(1).max(3) as usize };
            let project_path = self.projects[index].path.clone();
            let Some(id) = self.spawn_pane(&project_path, &project_path, size) else { return false };
            let project = &mut self.projects[index];
            if let Some(Tab::Term { root, active, zoomed, .. }) = project.tabs.get_mut(project.active_tab) {
                root.attach_right(id, main.width.max(1), width.saturating_sub(1));
                *active = id;
                *zoomed = false;
            }
            (id, None)
        } else {
            let prev = (!self.projects[index].tabs.is_empty()).then_some(self.projects[index].active_tab);
            let Some(id) = self.new_tab_named(None, None, false) else { return false };
            (id, prev)
        };
        let project = &mut self.projects[index];
        project.viewer_stash = project.viewer.take();
        project.viewer_prev_tab = prev_tab;
        project.preview_editor = Some(id);
        project.editor_pane = Some(id);
        if let Some(pane) = self.panes.get(&id) {
            pane.write(format!("exec {line}\r").into_bytes());
        }
        self.focus = Focus::Main;
        self.save_state();
        self.dirty = true;
        true
    }

    /// Ouvre le fichier d'une modification git dans l'éditeur, au début du premier bloc modifié.
    fn open_change_in_editor(&mut self, change: Change) {
        let Some(project) = self.project() else { return };
        let Some(repo) = project.repo.clone() else { return };
        let project_path = project.path.clone();
        let file = repo.root.join(&change.path).to_string_lossy().into_owned();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let line = match change.group {
                Group::Untracked => None,
                _ => repo.diff_change(&change).ok().and_then(|d| editor::first_hunk_line(&d)),
            };
            let target = editor::Target { file, line, col: None };
            let _ = tx.send(AppEvent::OpenEditor { project: project_path, target });
        });
    }

    /// Ouvre dans l'éditeur le fichier d'une ligne de l'arborescence (rien pour un dossier).
    fn open_file_row_in_editor(&mut self, idx: usize) {
        let Some(project) = self.project() else { return };
        let rows = project.tree_rows();
        let Some(TreeRowKind::Entry(entry)) = rows.get(idx).map(|r| &r.kind) else { return };
        if entry.is_dir {
            return;
        }
        let file = project.path.join(&entry.rel_path).to_string_lossy().into_owned();
        self.open_in_editor(editor::Target { file, line: None, col: None });
    }

    /// Ouvre dans l'éditeur le fichier affiché dans la colonne d'aperçu, à la ligne visible.
    fn open_viewer_in_editor(&mut self) {
        let height = self.hit.viewer_content.map(|r| r.height as usize).unwrap_or(20);
        let Some(viewer) = self.project().and_then(|p| p.viewer.as_ref()) else { return };
        let target = editor::Target { file: viewer.full_path.to_string_lossy().into_owned(), line: viewer_line(viewer, height), col: None };
        // Largeur de la colonne d'aperçu, séparateur compris : l'éditeur prend sa place.
        let width = self.hit.viewer_area.map(|r| r.width + 1).unwrap_or(40);
        self.open_in_editor_from(target, Some(width));
    }

    fn close_pane(&mut self, id: PaneId, ask: bool) {
        if ask {
            if let Some(name) = self.panes.get(&id).and_then(|p| p.foreground_process()) {
                self.set_modal(Modal::Confirm {
                    title: i18n::tr("Fermer ce terminal ?").into(),
                    body: i18n::trf("« {name} » est encore en cours d'exécution.", &[("name", &name)]),
                    action: Pending::ClosePane(id),
                });
                return;
            }
        }
        let Some(path) = self.pane_project.remove(&id) else { return };
        if matches!(
            self.modal,
            Modal::Search { pane, .. } if pane == id
        ) || matches!(
            self.modal,
            Modal::Confirm { action: Pending::ClosePane(pid), .. } if pid == id
        ) {
            self.modal = Modal::None;
        }
        self.panes.remove(&id);
        self.forget_pane_ui(id);
        let Some(index) = self.project_index(&path) else { return };
        let project = &mut self.projects[index];
        let mut empty_tab = None;
        for (t, tab) in project.tabs.iter_mut().enumerate() {
            if let Tab::Term { root, active, zoomed, .. } = tab {
                if root.panes().contains(&id) {
                    if root.remove(id) {
                        if *active == id {
                            *active = root.panes()[0];
                        }
                        *zoomed = false;
                    } else {
                        empty_tab = Some(t);
                    }
                    break;
                }
            }
        }
        if project.editor_pane == Some(id) {
            project.editor_pane = None;
        }
        let mut restored_tab = None;
        if project.preview_editor == Some(id) {
            // L'éditeur ouvert à la place de l'aperçu s'est fermé : l'aperçu revient (il se
            // recharge tout seul si le fichier a changé).
            project.preview_editor = None;
            let stash = project.viewer_stash.take();
            restored_tab = project.viewer_prev_tab.take();
            if project.viewer.is_none() {
                project.viewer = stash;
            }
        }
        if let Some(t) = empty_tab {
            project.tabs.remove(t);
            project.viewer_prev_tab = project.viewer_prev_tab.and_then(|prev| shift_tab_index_on_remove(prev, t));
            if let Some(mut prev) = restored_tab {
                if t < prev {
                    prev -= 1;
                }
                if prev < project.tabs.len() {
                    project.active_tab = prev;
                }
            } else if project.active_tab > t {
                project.active_tab -= 1;
            }
            if project.active_tab >= project.tabs.len() {
                project.active_tab = project.tabs.len().saturating_sub(1);
            }
            if Some(index) == self.active {
                self.last_tab_click = None;
                if matches!(self.drag, Some(Drag::Tab { .. })) {
                    self.drag = None;
                }
                match &mut self.modal {
                    Modal::RenameTab { index: ri, .. } => match shift_tab_index_on_remove(*ri, t) {
                        Some(next) => *ri = next,
                        None => self.modal = Modal::None,
                    },
                    Modal::Confirm { action: Pending::CloseTab(ci), .. } => match shift_tab_index_on_remove(*ci, t) {
                        Some(next) => *ci = next,
                        None => self.modal = Modal::None,
                    },
                    _ => {}
                }
                self.clear_active_tab_done();
            }
        }
        if matches!(self.modal, Modal::PaneMode { .. }) {
            let still_multi = self.project().is_some_and(|p| match p.tabs.get(p.active_tab) {
                Some(Tab::Term { root, .. }) => root.panes().len() >= 2,
                _ => false,
            });
            if !still_multi {
                self.modal = Modal::None;
            }
        }
        self.save_state();
        self.dirty = true;
    }

    fn close_current(&mut self) {
        let Some(project) = self.project() else { return };
        match project.tabs.get(project.active_tab) {
            Some(Tab::Term { active, .. }) => {
                let id = *active;
                self.close_pane(id, true);
            }
            Some(Tab::Doc { .. } | Tab::Agent { .. }) => self.close_doc_tab(),
            None => {}
        }
    }

    /// Ferme un onglet entier (tous ses terminaux), après confirmation si un programme tourne.
    pub fn close_tab(&mut self, index: usize, ask: bool) {
        let Some(project) = self.project() else { return };
        match project.tabs.get(index) {
            None => {}
            Some(Tab::Doc { .. } | Tab::Agent { .. }) => {
                if let Some(project) = self.project_mut() {
                    project.tabs.remove(index);
                    project.viewer_prev_tab = project.viewer_prev_tab.and_then(|prev| shift_tab_index_on_remove(prev, index));
                    if project.active_tab > index || project.active_tab >= project.tabs.len() {
                        project.active_tab = project.active_tab.saturating_sub(1).min(project.tabs.len().saturating_sub(1));
                    }
                }
            }
            Some(Tab::Term { root, .. }) => {
                let ids = root.panes();
                if ask {
                    let running: Vec<String> = ids.iter().filter_map(|id| self.panes.get(id).and_then(|p| p.foreground_process())).collect();
                    if !running.is_empty() {
                        self.set_modal(Modal::Confirm {
                            title: i18n::tr("Fermer cet onglet ?").into(),
                            body: i18n::trf("Toujours en cours d'exécution : {list}.", &[("list", &running.join(", "))]),
                            action: Pending::CloseTab(index),
                        });
                        return;
                    }
                }
                for id in &ids {
                    if matches!(self.modal, Modal::Search { pane, .. } if pane == *id) {
                        self.modal = Modal::None;
                    }
                    self.pane_project.remove(id);
                    self.panes.remove(id);
                    self.forget_pane_ui(*id);
                }
                if let Some(project) = self.project_mut() {
                    if project.editor_pane.is_some_and(|ed| ids.contains(&ed)) {
                        project.editor_pane = None;
                    }
                    let mut restored_tab = None;
                    if project.preview_editor.is_some_and(|ed| ids.contains(&ed)) {
                        project.preview_editor = None;
                        let stash = project.viewer_stash.take();
                        restored_tab = project.viewer_prev_tab.take();
                        if project.viewer.is_none() {
                            project.viewer = stash;
                        }
                    }
                    project.tabs.remove(index);
                    project.viewer_prev_tab = project.viewer_prev_tab.and_then(|prev| shift_tab_index_on_remove(prev, index));
                    if let Some(mut prev) = restored_tab {
                        if index < prev {
                            prev -= 1;
                        }
                        if prev < project.tabs.len() {
                            project.active_tab = prev;
                        } else if project.active_tab >= project.tabs.len() {
                            project.active_tab = project.tabs.len().saturating_sub(1);
                        }
                    } else if project.active_tab > index || project.active_tab >= project.tabs.len() {
                        project.active_tab = project.active_tab.saturating_sub(1).min(project.tabs.len().saturating_sub(1));
                    }
                }
                self.save_state();
            }
        }
        self.clear_active_tab_done();
        self.dirty = true;
    }

    fn close_doc_tab(&mut self) {
        if let Some(project) = self.project_mut() {
            let idx = project.active_tab;
            if matches!(project.tabs.get(idx), Some(Tab::Doc { .. } | Tab::Agent { .. })) {
                project.tabs.remove(idx);
                project.viewer_prev_tab = project.viewer_prev_tab.and_then(|prev| shift_tab_index_on_remove(prev, idx));
                if project.active_tab >= project.tabs.len() {
                    project.active_tab = project.tabs.len().saturating_sub(1);
                }
            }
        }
        self.clear_active_tab_done();
        self.dirty = true;
    }

    fn clear_active_tab_done(&mut self) {
        if let Some(project) = self.project_mut() {
            if let Some(Tab::Term { done, .. }) = project.tabs.get_mut(project.active_tab) {
                *done = false;
            }
        }
    }

    fn select_tab(&mut self, index: usize) {
        if let Some(project) = self.project_mut() {
            if index < project.tabs.len() {
                project.active_tab = index;
            }
        }
        self.clear_active_tab_done();
        self.focus = Focus::Main;
        self.dirty = true;
    }

    fn cycle_tab(&mut self, step: isize) {
        if let Some(project) = self.project_mut() {
            let n = project.tabs.len() as isize;
            if n > 0 {
                project.active_tab = ((project.active_tab as isize + step).rem_euclid(n)) as usize;
            }
        }
        self.clear_active_tab_done();
        self.dirty = true;
    }

    fn focus_direction(&mut self, dx: i32, dy: i32) {
        if self.focus == Focus::Viewer {
            if dx < 0 {
                self.focus = Focus::Main;
                self.dirty = true;
            }
            return;
        }
        let has_viewer = self.project().is_some_and(|p| p.viewer.is_some());
        let Some(current) = self.active_pane() else {
            if dx > 0 && has_viewer {
                self.focus = Focus::Viewer;
                self.dirty = true;
            }
            return;
        };
        if let Some(id) = find_neighbour(&self.hit.panes, current, dx, dy) {
            self.set_active_pane(id);
        } else if dx > 0 && has_viewer {
            self.focus = Focus::Viewer;
            self.dirty = true;
        }
    }

    fn set_active_pane(&mut self, id: PaneId) {
        if let Some(project) = self.project_mut() {
            if let Some(Tab::Term { active, .. }) = project.tabs.get_mut(project.active_tab) {
                *active = id;
            }
        }
        self.focus = Focus::Main;
        self.dirty = true;
    }

    fn toggle_zoom(&mut self) {
        let mut changed = false;
        if let Some(project) = self.project_mut() {
            if let Some(Tab::Term { zoomed, done, .. }) = project.tabs.get_mut(project.active_tab) {
                *zoomed = !*zoomed;
                if !*zoomed {
                    *done = false;
                }
                changed = true;
            }
        }
        if changed {
            self.save_state();
        }
        self.dirty = true;
    }

    /// Indique si ce terminal est actuellement sous les yeux de l'utilisateur.
    fn is_pane_visible(&self, project_idx: usize, tab_idx: usize, pane_id: PaneId) -> bool {
        if !self.focused_window || self.active != Some(project_idx) {
            return false;
        }
        let project = &self.projects[project_idx];
        if project.active_tab != tab_idx {
            return false;
        }
        match project.tabs.get(tab_idx) {
            Some(Tab::Term { active, zoomed, .. }) => !zoomed || *active == pane_id,
            _ => false,
        }
    }

    fn alert_label(&self, index: usize) -> String {
        let project = &self.projects[index];
        for parent in project.path.ancestors().skip(1) {
            let Ok(suffix) = project.path.strip_prefix(parent) else { continue };
            if !self.projects.iter().any(|p| p.path != project.path && p.path.ends_with(suffix)) {
                return util::one_line(&suffix.to_string_lossy());
            }
        }
        util::one_line(&project.path.to_string_lossy())
    }

    fn alert(&mut self, index: usize, body: String, bell: bool) {
        let active = self.active == Some(index);
        if !self.settings.notifications.allows(active) {
            return;
        }
        let now = Instant::now();
        if bell && self.projects[index].last_alert.is_some_and(|t| now.duration_since(t) < Duration::from_secs(10)) {
            return;
        }
        self.projects[index].last_alert = Some(now);
        if self.focused_window {
            self.toast(if active { body } else { format!("{} — {body}", self.alert_label(index)) });
            return;
        }
        let path = self.projects[index].path.clone();
        let title = format!("Sidetty — {}", self.alert_label(index));
        let tx = self.tx.clone();
        let action = i18n::tr("Ouvrir");
        let Some(token) = util::reserve_notification(&path) else {
            // En SSH ou en console, seule la sonnerie de l'hôte est disponible.
            if !cfg!(test) && !util::is_window_mode() {
                let mut out = std::io::stdout();
                let _ = out.write_all(b"\x07");
                let _ = out.flush();
            }
            return;
        };
        thread::spawn(move || {
            if util::desktop_notify(token, &title, &body, action) {
                let _ = tx.send(AppEvent::NotificationClicked(path));
            }
        });
    }

    fn notify_command_done(&mut self, project_idx: usize, tab_idx: usize, name: &str, secs: u64) {
        if let Some(Tab::Term { done, .. }) = self.projects[project_idx].tabs.get_mut(tab_idx) {
            *done = true;
        }
        let duration = crate::terminal::pane::format_duration(secs);
        let msg = i18n::trf("{name} terminé ({duration})", &[("name", &util::one_line(name)), ("duration", &duration)]);
        if self.active != Some(project_idx) && self.projects[project_idx].activity != Activity::Bell {
            self.projects[project_idx].activity = Activity::Done;
        }
        self.alert(project_idx, msg, false);
        self.dirty = true;
    }

    fn poll_command_watches(&mut self, now: Instant) {
        let mut finished = Vec::new();
        for (p_idx, project) in self.projects.iter().enumerate() {
            for (t_idx, tab) in project.tabs.iter().enumerate() {
                if let Tab::Term { root, .. } = tab {
                    for pane_id in root.panes() {
                        let Some(pane) = self.panes.get_mut(&pane_id) else { continue };
                        if pane.exited {
                            continue;
                        }
                        let fg = pane.foreground_process();
                        if let Some((name, secs)) = pane.cmd_watch.update(fg.as_deref(), now) {
                            finished.push((p_idx, t_idx, pane_id, name, secs));
                        }
                    }
                }
            }
        }
        for (p_idx, t_idx, pane_id, name, secs) in finished {
            if !self.is_pane_visible(p_idx, t_idx, pane_id) {
                self.notify_command_done(p_idx, t_idx, &name, secs);
            }
        }
    }

    // -- onglets : renommage et déplacement (parties A et B) ---------------- //

    fn open_rename_active_tab(&mut self) {
        let Some(project) = self.project() else { return };
        if project.tabs.is_empty() {
            self.toast(i18n::tr("Seuls les onglets de terminal se renomment"));
            return;
        }
        self.open_rename_tab(project.active_tab);
    }

    fn open_rename_tab(&mut self, index: usize) {
        let Some(project) = self.project() else { return };
        match project.tabs.get(index) {
            Some(Tab::Term { name, .. }) => {
                let current = name.as_deref().unwrap_or("");
                self.set_modal(Modal::RenameTab { index, input: TextInput::new(current) });
                self.dirty = true;
            }
            Some(_) => {
                self.toast(i18n::tr("Seuls les onglets de terminal se renomment"));
            }
            None => {}
        }
    }

    fn rename_tab(&mut self, index: usize, raw: &str) {
        let trimmed = raw.trim();
        let new_name = if trimmed.is_empty() { None } else { Some(trimmed.to_string()) };
        let mut changed = false;
        if let Some(project) = self.project_mut() {
            if let Some(Tab::Term { name, .. }) = project.tabs.get_mut(index) {
                if *name != new_name {
                    *name = new_name;
                    changed = true;
                }
            }
        }
        if changed {
            self.save_state();
        }
        self.dirty = true;
    }

    fn move_tab(&mut self, delta: isize) {
        let mut moved = false;
        if let Some(project) = self.project_mut() {
            let len = project.tabs.len();
            if len > 1 {
                let cur = project.active_tab;
                let target = cur as isize + delta;
                if target >= 0 && (target as usize) < len {
                    let dst = target as usize;
                    project.tabs.swap(cur, dst);
                    project.active_tab = dst;
                    project.viewer_prev_tab = project.viewer_prev_tab.map(|prev| shift_tab_index_on_move(prev, cur, dst));
                    moved = true;
                }
            }
        }
        if moved {
            self.save_state();
            self.dirty = true;
        }
    }

    // -- panneaux : déplacement et redimensionnement au clavier (partie C) -- //

    fn open_pane_mode(&mut self, kind: PaneModeKind) {
        let can_open = self.project().is_some_and(|p| match p.tabs.get(p.active_tab) {
            Some(Tab::Term { root, .. }) => root.panes().len() >= 2,
            _ => false,
        });
        if !can_open {
            self.toast(i18n::tr("Il faut au moins deux panneaux"));
            return;
        }
        if let Some(project) = self.project_mut() {
            if let Some(Tab::Term { zoomed, .. }) = project.tabs.get_mut(project.active_tab) {
                *zoomed = false;
            }
        }
        self.focus = Focus::Main;
        self.set_modal(Modal::PaneMode { kind, changed: false });
        self.dirty = true;
    }

    fn exit_pane_mode(&mut self, kind: PaneModeKind, changed: bool) {
        if changed && kind == PaneModeKind::Resize {
            self.save_state();
        }
        self.dirty = true;
    }

    fn move_active_pane(&mut self, dx: i32, dy: i32) {
        let split_area = self.hit.split_area;
        let fallback = self.hit.panes.clone();
        let mut swapped = false;
        if let Some(project) = self.project_mut() {
            if let Some(Tab::Term { root, active, .. }) = project.tabs.get_mut(project.active_tab) {
                let panes = if split_area.width > 0 && split_area.height > 0 {
                    let mut v = Vec::new();
                    root.layout(split_area, &mut v, &mut Vec::new());
                    v
                } else {
                    fallback
                };
                if let Some(neighbour) = find_neighbour(&panes, *active, dx, dy) {
                    swapped = root.swap(*active, neighbour);
                }
            }
        }
        if swapped {
            self.save_state();
            self.dirty = true;
        }
    }

    fn resize_active_pane(&mut self, dir: Dir, grow: bool) -> bool {
        let area = if self.hit.split_area.width > 0 && self.hit.split_area.height > 0 {
            self.hit.split_area
        } else {
            let size = self.content_size();
            Rect::new(0, 0, size.cols as u16, size.lines as u16)
        };
        let mut changed = false;
        if let Some(project) = self.project_mut() {
            if let Some(Tab::Term { root, active, .. }) = project.tabs.get_mut(project.active_tab) {
                changed = root.resize(*active, dir, grow, area);
            }
        }
        if changed {
            self.dirty = true;
        }
        changed
    }

    fn running_processes(&self) -> Vec<String> {
        let mut names = Vec::new();
        for (id, pane) in &self.panes {
            if let Some(name) = pane.foreground_process() {
                let project = self.pane_project.get(id).and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                names.push(format!("{name} ({project})"));
            }
        }
        names.sort();
        names
    }

    fn request_quit(&mut self) {
        let running = self.running_processes();
        if running.is_empty() {
            self.quit = true;
        } else {
            self.set_modal(Modal::Confirm {
                title: i18n::tr("Quitter Sidetty ?").into(),
                body: i18n::trf("Toujours en cours d'exécution : {list}.", &[("list", &running.join(", "))]),
                action: Pending::Quit,
            });
        }
    }

    pub fn shutdown(&mut self) {
        // Quitter pendant l'assistant : annule les aperçus et ne marque pas l'assistant comme terminé.
        self.set_modal(Modal::None);
        if !cfg!(test) {
            nested::cleanup();
        }
        self.save_state();
        for pane in self.panes.values() {
            pane.shutdown();
        }
        util::withdraw_desktop_notifications();
    }

    pub fn path_links(&self) -> PathLinks {
        self.settings.path_links
    }

    // ------------------------------------------------------------------ //
    // Assistant de premier lancement
    // ------------------------------------------------------------------ //

    pub fn open_setup(&mut self, first_run: bool) {
        let env = |k: &str| std::env::var(k).ok();
        let system_lang = i18n::detect(None, env);
        let original_lang = i18n::current();
        let current_theme_id = self.theme.as_ref().map(|t| t.id.clone());
        let items = setup::collect_instruction_items(&util::home_dir());
        // Helix téléchargé par sidetty compte comme installé (il sert pour `editor = "hx"`).
        let managed_hx = editor::managed_hx_from_env().is_some();
        let editor_choices = setup::collect_editor_choices(&|p| editor::in_path(p) || (p == "hx" && managed_hx));
        let auto_editor = setup::detect_auto_editor_from_env();
        let distro = editor::distro_from_system();
        let mut state = SetupState::new(
            first_run,
            self.settings.language.as_deref(),
            original_lang,
            system_lang,
            current_theme_id,
            self.settings.agents,
            themes::all(),
            items,
            self.settings.editor.as_deref(),
            editor_choices,
            auto_editor,
            distro,
        );
        state.open_in_editor = self.settings.path_links == PathLinks::Editor;
        state.helix_download = self.settings.helix_download && editor::helix_asset(std::env::consts::ARCH).is_some();
        i18n::init(state.preview_lang());
        self.set_modal(Modal::Setup(Box::new(state)));
        self.dirty = true;
    }

    fn sync_setup_preview(&mut self, setup: &SetupState) {
        i18n::init(setup.preview_lang());
        self.theme = setup.preview_theme_id().and_then(themes::find);
        self.dirty = true;
    }

    fn cancel_setup(&mut self, setup: SetupState) {
        let cancel = setup.cancel();
        i18n::init(cancel.restore_lang);
        self.theme = cancel.restore_theme_id.as_deref().and_then(themes::find);
        self.state.setup_done = true;
        self.save_state();
        self.dirty = true;
    }

    fn apply_agents_enabled(&mut self, enabled: bool) {
        self.settings.agents = enabled;
        if enabled {
            let now = Instant::now();
            self.last_agents_all_poll = now.checked_sub(AGENTS_POLL_ALL).unwrap_or(now);
            self.last_agents_poll = now.checked_sub(AGENTS_POLL_ACTIVE).unwrap_or(now);
        } else {
            for p in &mut self.projects {
                p.agents.clear();
                p.last_active_agent = None;
            }
            if self.section == Section::Agents {
                self.leave_hidden_agents_section();
            }
        }
    }

    fn apply_setup_outcome(&mut self, outcome: SetupOutcome) {
        let config_path = util::config_dir().join("config.toml");
        let agents_toml = if outcome.agents_enabled { "true" } else { "false" };
        let editor_toml = outcome.editor_toml();
        let mut errors: Vec<String> = Vec::new();
        let mut values = vec![("language", Some(outcome.language_toml)), ("agents", Some(agents_toml))];
        // « Garder la valeur actuelle » : la clé `editor` n'est ni réécrite ni retirée.
        if !outcome.editor_keep {
            values.push(("editor", editor_toml.as_deref()));
        }
        // Clic sur un fichier : « editor », ou clé retirée pour l'aperçu (valeur par défaut).
        values.push(("path_links", outcome.open_in_editor.then_some("\"editor\"")));
        if let Err(e) = crate::config::set_config_values(&config_path, &values) {
            errors.push(e);
        }

        self.settings.language = outcome.language_setting;
        if !outcome.editor_keep {
            self.settings.editor = outcome.editor.map(|cmd| vec![cmd]);
        }
        self.settings.path_links = if outcome.open_in_editor { PathLinks::Editor } else { PathLinks::Preview };
        i18n::init(outcome.effective_lang);
        self.apply_agents_enabled(outcome.agents_enabled);
        self.theme = outcome.theme_id.as_deref().and_then(themes::find);
        self.state.setup_done = true;
        self.save_state();

        for path in &outcome.instruction_files_to_write {
            if let Err(e) = agents::upsert_instructions(path) {
                let shown = util::shorten_home(path);
                errors.push(format!("{shown} : {e}"));
            }
        }

        if !errors.is_empty() {
            self.error(i18n::tr("Assistant de configuration"), &errors.join("\n"));
        }
        if outcome.install_helix {
            self.open_helix_install(false);
        }
        self.dirty = true;
    }

    // ------------------------------------------------------------------ //
    // Messages
    // ------------------------------------------------------------------ //

    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), false, Instant::now()));
        self.dirty = true;
    }

    pub fn toast_error(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), true, Instant::now()));
        self.dirty = true;
    }

    // ------------------------------------------------------------------ //
    // sidetty lancé dans sidetty
    // ------------------------------------------------------------------ //

    /// Un sidetty-tui lancé dans un de nos terminaux allait ouvrir sa propre fenêtre : choix
    /// mémorisé (`nested_launch`), sinon fenêtre de choix (après celle déjà ouverte) entre ce
    /// terminal et une nouvelle fenêtre. Le lanceur applique lui-même la réponse.
    fn nested_launch(&mut self, req: nested::Request, stream: Option<UnixStream>) {
        if let Some(choice) = self.settings.nested_launch.remembered() {
            nested::reply(stream, choice);
            return;
        }
        if !matches!(self.modal, Modal::None | Modal::Palette { .. } | Modal::ContextMenu { .. } | Modal::Help { .. } | Modal::Hints { .. }) {
            self.nested_queue.push_back((req, stream));
            return;
        }
        self.set_modal(Modal::NestedLaunch { dirs: req.dirs, stream, remember: false, selected: nested::Choice::Here });
        self.dirty = true;
    }

    /// Oublie le choix mémorisé : la question sera reposée au prochain lancement.
    fn nested_ask_again(&mut self) {
        self.settings.nested_launch = nested::Policy::Ask;
        if self.persist {
            if let Err(err) = crate::config::set_config_values(&util::config_dir().join("config.toml"), &[("nested_launch", Some("\"ask\""))]) {
                self.toast_error(err);
                return;
            }
        }
        self.toast(i18n::tr("sidetty dans sidetty : la question sera posée à chaque fois"));
    }

    /// Valide la fenêtre de choix : mémorise le choix si demandé, puis répond au lanceur.
    fn confirm_nested(&mut self, stream: Option<UnixStream>, remember: bool, choice: nested::Choice) {
        if remember {
            if let Some(value) = nested::Policy::config_value(choice) {
                self.settings.nested_launch = if choice == nested::Choice::Here { nested::Policy::Here } else { nested::Policy::Window };
                if self.persist {
                    if let Err(err) = crate::config::set_config_values(&util::config_dir().join("config.toml"), &[("nested_launch", Some(value))]) {
                        self.toast_error(err);
                    }
                }
            }
        }
        nested::reply(stream, choice);
    }

    // ------------------------------------------------------------------ //
    // Mises à jour
    // ------------------------------------------------------------------ //

    /// Montre la version connue (cache) puis, au plus une fois par jour, interroge GitHub
    /// hors du fil de l'interface (`check_updates = false` : jamais).
    fn start_update_check(&mut self) {
        if !self.settings.check_updates || self.update.checking {
            return;
        }
        self.update.last_check = Some(Instant::now());
        let cache = update::load_cache(&update::cache_path());
        if let Some(release) = update::pending(&cache, env!("CARGO_PKG_VERSION")) {
            self.show_update(release);
        }
        if !update::due(&cache, util::now_secs()) {
            return;
        }
        self.update.checking = true;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(AppEvent::UpdateChecked(update::fetch().ok()));
        });
    }

    fn update_checked(&mut self, release: Option<Release>) {
        self.update.checking = false;
        let path = update::cache_path();
        let mut cache = if self.persist { update::load_cache(&path) } else { update::Cache::default() };
        update::record(&mut cache, release.as_ref(), util::now_secs());
        if self.persist {
            update::save_cache(&path, &cache);
        }
        if let Some(release) = update::pending(&cache, env!("CARGO_PKG_VERSION")) {
            self.show_update(release);
        }
    }

    fn show_update(&mut self, release: Release) {
        if self.update.release.as_ref() != Some(&release) {
            self.update.release = Some(release);
            self.update.popup = true;
            self.dirty = true;
        }
    }

    /// Commande d'installation de la nouvelle version, selon la façon dont sidetty est installé.
    pub fn update_install_command(&self) -> Option<String> {
        let exe = std::env::current_exe().ok()?;
        let exe = exe.canonicalize().unwrap_or(exe);
        update::install_command(&exe, &util::home_dir(), editor::in_path, update::dir_writable)
    }

    pub fn update_button(&mut self, button: UpdateButton) {
        let Some(release) = self.update.release.clone() else { return };
        self.dirty = true;
        match button {
            UpdateButton::Close => self.update.popup = false,
            UpdateButton::Notes => self.open_uri(&release.url),
            UpdateButton::Skip => {
                if self.persist {
                    let path = update::cache_path();
                    let mut cache = update::load_cache(&path);
                    cache.skipped = Some(release.version.clone());
                    update::save_cache(&path, &cache);
                }
                self.update.release = None;
                self.update.popup = false;
                self.toast(i18n::trf("Version {version} ignorée", &[("version", &release.version)]));
            }
            UpdateButton::Install => {
                let Some(cmd) = self.update_install_command() else {
                    self.open_uri(&release.url);
                    return;
                };
                if self.active.is_none() {
                    self.toast(i18n::trf("Pour mettre à jour sidetty, lance dans un terminal : {cmd}", &[("cmd", &cmd)]));
                    return;
                }
                let name = i18n::trf("Mettre à jour sidetty {version}", &[("version", &release.version)]);
                let Some(id) = self.new_tab_named(None, Some(name), false) else { return };
                if let Some(pane) = self.panes.get(&id) {
                    pane.write(cmd.into_bytes());
                }
                self.update.popup = false;
                self.toast(i18n::tr("Appuie sur Entrée dans ce terminal pour installer la mise à jour, puis redémarre sidetty."));
            }
        }
    }

    fn open_uri(&mut self, uri: &str) {
        if let Err(err) = util::open_uri(uri) {
            self.toast_error(i18n::trf("Impossible d'ouvrir le lien : {err}", &[("err", &err)]));
        }
    }

    /// Ouvre un lien ; un chemin va dans l'aperçu ou l'éditeur selon `path_links`.
    pub fn open_link(&mut self, pane_id: Option<PaneId>, link: Link) {
        let editor = self.settings.path_links == PathLinks::Editor;
        self.open_link_as(pane_id, link, editor);
    }

    fn open_link_as(&mut self, pane_id: Option<PaneId>, link: Link, in_editor: bool) {
        match link.kind {
            LinkKind::Url => self.open_uri(&link.text),
            LinkKind::Path => {
                let Some(project) = self.project() else { return };
                let project_root = project.path.clone();
                let cwd = pane_id
                    .and_then(|id| self.panes.get(&id))
                    .map(|p| p.current_dir())
                    .unwrap_or_else(|| project_root.clone());
                let Some((canon, rel_proj)) = links::resolve_path(&link.text, &cwd, &project_root) else {
                    self.toast(i18n::trf("Fichier introuvable dans le projet : {path}", &[("path", &link.text)]));
                    return;
                };
                if in_editor {
                    let file = canon.to_string_lossy().into_owned();
                    self.open_in_editor(editor::Target { file, line: link.line, col: link.col });
                    return;
                }
                if link.line.is_none() {
                    if let Some(change) = find_change_for_path(project, &canon) {
                        self.open_change(change);
                        return;
                    }
                }
                self.open_preview_at(rel_proj, link.line);
            }
            LinkKind::Commit => {
                let sha = link.text;
                let Some(project) = self.project() else { return };
                let Some(repo) = project.repo.clone() else {
                    self.toast(i18n::trf("Commit introuvable : {sha}", &[("sha", &sha)]));
                    return;
                };
                let project_path = project.path.clone();
                let tx = self.tx.clone();
                thread::spawn(move || {
                    let commit = repo.lookup_commit(&sha);
                    let _ = tx.send(AppEvent::Git(GitMsg::CommitLookup { project: project_path, sha, commit }));
                });
            }
        }
    }

    fn open_hints(&mut self) {
        let Some(project) = self.project() else {
            self.toast(i18n::tr("Aucun lien, chemin ou commit visible"));
            return;
        };
        let project_root = project.path.clone();
        let Some(pane_id) = self.active_pane() else {
            self.toast(i18n::tr("Aucun lien, chemin ou commit visible"));
            return;
        };
        let Some(pane) = self.panes.get(&pane_id) else {
            self.toast(i18n::tr("Aucun lien, chemin ou commit visible"));
            return;
        };
        let cwd = pane.current_dir();
        let candidates: Vec<(Link, Point, Point)> = pane
            .visible_links()
            .into_iter()
            .filter(|(link, _, _)| match link.kind {
                LinkKind::Url | LinkKind::Commit => true,
                LinkKind::Path => links::resolve_path(&link.text, &cwd, &project_root).is_some(),
            })
            .collect();
        if candidates.is_empty() {
            self.toast(i18n::tr("Aucun lien, chemin ou commit visible"));
            return;
        }
        let labels = links::hint_labels(candidates.len());
        let hints: Vec<Hint> = candidates
            .into_iter()
            .zip(labels)
            .map(|((link, start, end), label)| Hint { label, link, start, end })
            .collect();
        self.focus = Focus::Main;
        self.clear_hover_link();
        self.set_modal(Modal::Hints { pane: pane_id, hints, typed: String::new() });
        self.dirty = true;
    }

    /// Lignes affichées par cette zone de texte, dans le projet actif.
    fn text_lines(&self, surface: Surface) -> &[Line<'static>] {
        let Some(project) = self.project() else { return &[] };
        match (surface, project.tabs.get(project.active_tab)) {
            (Surface::Viewer, _) => project.viewer.as_ref().map_or(&[], |v| &v.cached_lines),
            (Surface::Doc, Some(Tab::Doc { lines, .. })) => lines,
            (Surface::AgentLog, Some(Tab::Agent { cache, .. })) => &cache.lines,
            _ => &[],
        }
    }

    /// Sélection à dessiner dans cette zone ; oubliée si ses lignes ont changé depuis.
    pub fn text_selection_for<'a>(selection: &'a mut Option<TextSelection>, view: &TextView) -> Option<&'a Selection> {
        if selection.as_ref().is_some_and(|s| s.surface == view.surface && s.stamp != view.stamp) {
            *selection = None;
        }
        selection.as_ref().filter(|s| s.surface == view.surface).map(|s| &s.range)
    }

    /// Clic dans l'aperçu, un diff ou un journal : début d'une sélection, ou sa suite avec Maj.
    fn start_text_selection(&mut self, mouse: &MouseEvent) -> bool {
        let (x, y) = (mouse.column, mouse.row);
        let Some(view) = self.hit.text_views.iter().find(|v| v.area.contains((x, y).into())).copied() else { return false };
        let spot = (view.top + (y - view.area.y) as usize, (x - view.area.x) as usize);
        match &mut self.text_selection {
            Some(s) if mouse.modifiers.contains(KeyModifiers::SHIFT) && s.surface == view.surface => {
                s.range.extend(spot);
                s.dragging = true;
            }
            _ => {
                let range = self.text_clicks.press(spot, Instant::now(), MULTI_CLICK_WINDOW);
                self.text_selection = Some(TextSelection { surface: view.surface, stamp: view.stamp, dragging: true, range });
            }
        }
        true
    }

    /// Suite d'un glisser commencé dans un texte ; au-delà du bord, le texte défile.
    fn drag_text_selection(&mut self, x: u16, y: u16) -> bool {
        let Some(sel) = self.text_selection.as_mut().filter(|s| s.dragging) else { return false };
        let surface = sel.surface;
        let Some(view) = self.hit.text_views.iter().find(|v| v.surface == surface).copied() else { return true };
        let area = view.area;
        let row = y.clamp(area.y, area.bottom().saturating_sub(1).max(area.y)) - area.y;
        let col = x.clamp(area.x, area.right().max(area.x)) - area.x;
        sel.range.extend((view.top + row as usize, col as usize));
        if y < area.y {
            self.scroll_text(surface, true, 1);
        } else if y >= area.bottom() {
            self.scroll_text(surface, false, 1);
        }
        true
    }

    /// Fin du glisser : le texte choisi est copié, comme dans un terminal.
    fn end_text_selection(&mut self) -> bool {
        if !self.text_selection.as_ref().is_some_and(|s| s.dragging) {
            return false;
        }
        if let Some(text) = self.take_dragged_text() {
            self.copy_selection(text);
        }
        true
    }

    /// Termine le glisser et rend le texte choisi ; un simple clic n'en choisit aucun.
    pub(crate) fn take_dragged_text(&mut self) -> Option<String> {
        let sel = self.text_selection.as_mut()?;
        sel.dragging = false;
        let sel = self.text_selection.as_ref()?;
        let text = sel.range.text(self.text_lines(sel.surface));
        if text.is_empty() {
            self.text_selection = None;
            return None;
        }
        Some(text)
    }

    fn scroll_text(&mut self, surface: Surface, up: bool, step: usize) {
        let height = match surface {
            Surface::Viewer => self.hit.viewer_content,
            Surface::Doc => self.hit.doc_area,
            Surface::AgentLog => self.hit.agent_log_area,
        }
        .map_or(20, |r| r.height as usize);
        let Some(project) = self.project_mut() else { return };
        let moved = |scroll: usize, max: usize| if up { scroll.saturating_sub(step) } else { (scroll + step).min(max) };
        match (surface, project.tabs.get_mut(project.active_tab)) {
            (Surface::Viewer, _) => {
                if let Some(viewer) = project.viewer.as_mut() {
                    let max = viewer.cached_lines.len().saturating_sub(height);
                    viewer.scroll = moved(viewer.scroll, max);
                    viewer.at_bottom = viewer.scroll >= max;
                }
            }
            (Surface::Doc, Some(Tab::Doc { lines, scroll, .. })) => {
                *scroll = moved(*scroll, lines.len().saturating_sub(height));
            }
            (Surface::AgentLog, Some(Tab::Agent { cache, scroll, follow, .. })) => {
                let max = cache.lines.len().saturating_sub(height);
                if *follow {
                    *scroll = max;
                }
                *scroll = moved(*scroll, max);
                *follow = !up && *scroll >= max;
            }
            _ => {}
        }
    }

    fn copy_selection(&mut self, text: String) {
        let count = text.chars().count().to_string();
        util::copy_to_clipboard(&text, &mut self.clipboard);
        util::set_primary(&text, &mut self.clipboard);
        self.last_selection = Some(text);
        self.toast(i18n::trf("Copié ({n} caractères)", &[("n", &count)]));
    }

    fn clear_hover_link(&mut self) {
        self.hover_cell = None;
        if self.hover_link.take().is_some() {
            self.dirty = true;
        }
    }

    fn update_hover_link(&mut self, id: PaneId, col: u16, row: u16) {
        if self.hover_cell == Some((id, col, row)) {
            return;
        }
        self.hover_cell = Some((id, col, row));
        let next = self.panes.get(&id).and_then(|p| p.link_range_at(col, row)).map(|(s, e)| (id, s, e));
        if self.hover_link != next {
            self.hover_link = next;
            self.dirty = true;
        }
    }

    fn open_context_menu(&mut self, pane: PaneId, col: u16, row: u16, x: u16, y: u16) {
        let (has_selection, link) = match self.panes.get(&pane) {
            Some(p) => (p.has_selection(), p.link_at(col, row)),
            None => return,
        };
        let mut items = vec![
            ContextEntry::Item { label: i18n::tr("Copier"), shortcut: "", action: ContextAction::Copy, enabled: has_selection },
            ContextEntry::Item { label: i18n::tr("Coller"), shortcut: "", action: ContextAction::Paste, enabled: true },
            ContextEntry::Item { label: i18n::tr("Tout sélectionner"), shortcut: "", action: ContextAction::SelectAll, enabled: true },
        ];
        if link.is_some() {
            items.push(ContextEntry::Separator);
            items.push(ContextEntry::Item { label: i18n::tr("Ouvrir le lien"), shortcut: "", action: ContextAction::OpenLink, enabled: true });
            if link.as_ref().is_some_and(|l| l.kind == LinkKind::Path) {
                items.push(ContextEntry::Item { label: i18n::tr("Ouvrir dans l'éditeur"), shortcut: "", action: ContextAction::OpenInEditor, enabled: true });
            }
            items.push(ContextEntry::Item { label: i18n::tr("Copier le lien"), shortcut: "", action: ContextAction::CopyLink, enabled: true });
        }
        items.push(ContextEntry::Separator);
        items.push(ContextEntry::Item { label: i18n::tr("Diviser à droite"), shortcut: i18n::tr("Alt+Maj+D"), action: ContextAction::SplitRight, enabled: true });
        items.push(ContextEntry::Item { label: i18n::tr("Diviser en bas"), shortcut: i18n::tr("Alt+Maj+E"), action: ContextAction::SplitDown, enabled: true });
        items.push(ContextEntry::Item { label: i18n::tr("Nouvel onglet"), shortcut: i18n::tr("Alt+Maj+T"), action: ContextAction::NewTab, enabled: true });
        items.push(ContextEntry::Separator);
        items.push(ContextEntry::Item { label: i18n::tr("Fermer ce terminal"), shortcut: i18n::tr("Alt+Maj+W"), action: ContextAction::ClosePane, enabled: true });
        let selected = items
            .iter()
            .position(|it| matches!(it, ContextEntry::Item { enabled: true, .. }))
            .unwrap_or(0);
        self.clear_hover_link();
        self.set_modal(Modal::ContextMenu { pane: Some(pane), x, y, link, items, selected });
        self.dirty = true;
    }

    /// Menu d'un projet, ouvert par un clic droit sur la liste des projets (ou `Espace`) : active ce
    /// projet, puis propose ses actions courantes avec leur raccourci.
    pub fn open_project_menu(&mut self, index: usize, x: u16, y: u16) {
        let Some(project) = self.projects.get(index) else { return };
        // Dépôt pas encore lu : on propose quand même le worktree (l'action dira ce qu'il en est).
        let is_git = project.repo.is_some() || !project.discovered;
        let ids = project_menu::entry_ids(is_git, project.worktree_of.is_some());
        if self.active != Some(index) {
            self.activate(index);
        }
        self.section = Section::Projects;
        let items: Vec<ContextEntry> = ids
            .into_iter()
            .filter_map(|id| {
                if id == project_menu::SEPARATOR {
                    return Some(ContextEntry::Separator);
                }
                let action = match id {
                    "new-terminal" => ContextAction::ProjectNewTab,
                    "quick-open" => ContextAction::ProjectQuickOpen,
                    "search" => ContextAction::ProjectSearch,
                    "editor" => ContextAction::ProjectEditor,
                    "new-worktree" => ContextAction::ProjectNewWorktree,
                    "remove-worktree" => ContextAction::ProjectRemoveWorktree,
                    "remove" => ContextAction::ProjectRemove,
                    _ => return None,
                };
                let (label, shortcut) = project_menu::label_and_shortcut(id);
                Some(ContextEntry::Item { label, shortcut, action, enabled: true })
            })
            .collect();
        self.clear_hover_link();
        self.set_modal(Modal::ContextMenu { pane: None, x, y, link: None, items, selected: 0 });
        self.dirty = true;
    }

    /// Lance une action du menu d'un projet sur le projet actif ; `false` si `action` n'en est pas une.
    fn run_project_menu_action(&mut self, action: ContextAction) -> bool {
        match action {
            ContextAction::ProjectNewTab => {
                self.focus = Focus::Main;
                self.run_action(Action::NewTab);
            }
            ContextAction::ProjectQuickOpen => self.run_action(Action::QuickOpen),
            ContextAction::ProjectSearch => self.run_action(Action::SearchProject),
            ContextAction::ProjectEditor => {
                self.focus = Focus::Main;
                self.run_action(Action::EditorOpenProject);
            }
            ContextAction::ProjectNewWorktree => self.run_action(Action::NewWorktree),
            ContextAction::ProjectRemoveWorktree => self.run_action(Action::RemoveWorktree),
            ContextAction::ProjectRemove => {
                if let Some(index) = self.active {
                    self.ask_remove_project(index);
                }
            }
            _ => return false,
        }
        true
    }

    fn run_context_action(&mut self, pane: Option<PaneId>, link: Option<Link>, action: ContextAction) {
        if self.run_project_menu_action(action) {
            return;
        }
        let branch_action = match action {
            ContextAction::BranchOpenProject => Some("open-project"),
            ContextAction::BranchOpenWorktree => Some("open-worktree"),
            ContextAction::BranchNewWorktree => Some("new-worktree"),
            ContextAction::BranchSwitch => Some("switch"),
            _ => None,
        };
        if let Some(id) = branch_action {
            if let Some((main, name)) = self.branch_menu_target.take() {
                self.run_branch_action(&main, &name, Some(id));
            }
            return;
        }
        match action {
            ContextAction::WindowMinimize => return self.request_window(WindowRequest::Minimize),
            ContextAction::WindowMaximize => return self.request_window(WindowRequest::ToggleMaximize),
            ContextAction::WindowFullscreen => return self.request_window(WindowRequest::ToggleFullscreen),
            _ => {}
        }
        let Some(pane_id) = pane else { return };
        match action {
            ContextAction::Copy => {
                if let Some(text) = self.panes.get(&pane_id).and_then(|p| p.selected_text()) {
                    self.copy_selection(text);
                }
            }
            ContextAction::Paste => match util::read_clipboard(&mut self.clipboard) {
                Some(text) => {
                    if !text.is_empty() {
                        if let Some(pane) = self.panes.get(&pane_id) {
                            pane.paste(&text);
                        }
                    }
                }
                None => self.toast_error(i18n::tr("Presse-papiers illisible : colle avec le raccourci de ton terminal")),
            },
            ContextAction::SelectAll => {
                if let Some(text) = self.panes.get_mut(&pane_id).and_then(|p| p.select_all()) {
                    self.copy_selection(text);
                }
            }
            ContextAction::OpenLink => {
                if let Some(link) = link {
                    self.open_link(Some(pane_id), link);
                }
            }
            ContextAction::OpenInEditor => {
                if let Some(link) = link {
                    self.open_link_as(Some(pane_id), link, true);
                }
            }
            ContextAction::CopyLink => {
                if let Some(link) = link {
                    let text = link.copy_text();
                    util::copy_to_clipboard(&text, &mut self.clipboard);
                    self.toast(i18n::tr("Lien copié"));
                }
            }
            ContextAction::SplitRight => {
                self.set_active_pane(pane_id);
                self.run_action(Action::SplitRight);
            }
            ContextAction::SplitDown => {
                self.set_active_pane(pane_id);
                self.run_action(Action::SplitDown);
            }
            ContextAction::NewTab => {
                self.set_active_pane(pane_id);
                self.run_action(Action::NewTab);
            }
            ContextAction::ClosePane => {
                self.set_active_pane(pane_id);
                self.run_action(Action::ClosePane);
            }
            _ => {}
        }
    }

    /// Demande confirmation avant de retirer un projet de la liste (ses fichiers restent).
    fn ask_remove_project(&mut self, index: usize) {
        let Some(p) = self.projects.get(index) else { return };
        let path = p.path.clone();
        let name = p.name.clone();
        let running: Vec<String> = self
            .pane_project
            .iter()
            .filter(|(_, pp)| **pp == path)
            .filter_map(|(id, _)| self.panes.get(id).and_then(|pane| pane.foreground_process()))
            .collect();
        let body = if running.is_empty() {
            i18n::tr("Ses terminaux seront fermés.").to_string()
        } else {
            i18n::trf("Ses terminaux seront fermés. Toujours en cours : {list}.", &[("list", &running.join(", "))])
        };
        self.set_modal(Modal::Confirm {
            title: i18n::trf("Retirer « {name} » de la liste ?", &[("name", &name)]),
            body,
            action: Pending::RemoveProject(path),
        });
    }

    pub fn error(&mut self, title: &str, body: &str) {
        let mut body = body.to_string();
        if body.contains("terminal prompts disabled") || body.contains("Permission denied") || body.contains("could not read Username") {
            body.push_str("\n\n");
            body.push_str(i18n::tr("Authentification requise : lance la commande une fois dans un terminal pour enregistrer tes identifiants."));
        }
        self.set_modal(Modal::Error { title: title.to_string(), body, scroll: 0 });
        self.dirty = true;
    }

    // ------------------------------------------------------------------ //
    // Git
    // ------------------------------------------------------------------ //

    fn request_refresh(&mut self, index: usize, delay: Duration, auto: bool) {
        let now = Instant::now();
        let project = &mut self.projects[index];
        let mut due = now + delay;
        if auto && project.next_auto > due {
            due = project.next_auto;
        }
        project.refresh_due = Some(match project.refresh_due {
            Some(existing) => existing.min(due),
            None => due,
        });
    }

    fn start_refresh(&mut self, index: usize) {
        let project = &mut self.projects[index];
        if project.inflight {
            project.again = true;
            project.refresh_due = None;
            return;
        }
        project.inflight = true;
        project.refresh_due = None;
        project.last_poll = Instant::now();
        let id = project.id;
        let path = project.path.clone();
        let repo = project.repo.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let start = Instant::now();
            let repo = repo.or_else(|| Repo::discover(&path));
            let status = repo.as_ref().map(|r| r.status());
            let main_root = repo.as_ref().filter(|r| r.worktree_of.is_none() && is_repo_root(&path, r));
            let worktrees = main_root.and_then(|r| worktree::linked_worktrees(&r.root, &r.git_dir));
            let branches = main_root.and_then(|r| r.local_branches().ok());
            let _ = tx.send(AppEvent::Git(GitMsg::Status { project: id, repo, status, worktrees, branches, cost: start.elapsed() }));
        });
    }

    fn reload_graph(&mut self, force: bool) {
        let all = self.all_branches;
        let Some(index) = self.active else { return };
        let project = &mut self.projects[index];
        let Some(repo) = project.repo.clone() else { return };
        let st = project.status.as_ref();
        let key: GraphKey = (st.map(|s| s.refs_sig).unwrap_or(0), st.and_then(|s| s.oid.clone()), st.and_then(|s| s.upstream.clone()), all);
        if !force && project.graph_key.as_ref() == Some(&key) {
            return;
        }
        project.graph_key = Some(key.clone());
        let limit = project.graph_limit;
        let id = project.id;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let commits = repo.log(limit, all);
            let count = commits.len();
            // Largeur des couloirs : calculée à l'affichage, sur les seules lignes visibles.
            let (rows, _) = graph::build(commits);
            let _ = tx.send(AppEvent::Git(GitMsg::Log { project: id, key, rows, count }));
        });
    }

    fn spawn_git_op<F>(&mut self, desc: &str, success: Option<String>, commit: bool, lock: GitLock, op: F)
    where
        F: FnOnce(&Repo) -> git::GitResult<String> + Send + 'static,
    {
        let Some(project) = self.project() else { return };
        let Some(repo) = project.repo.clone() else {
            if project.discovered {
                self.toast(i18n::tr("Ce dossier n'est pas un dépôt git"));
            } else {
                self.toast(i18n::tr("Lecture du dépôt…"));
            }
            return;
        };
        let id = project.id;
        let submitted = commit.then(|| project.draft.clone());
        let lock = matches!(lock, GitLock::Project).then(|| project.write_lock.clone());
        let tx = self.tx.clone();
        let desc = desc.to_string();
        self.busy += 1;
        self.dirty = true;
        thread::spawn(move || {
            let result = match lock {
                Some(mutex) => {
                    let _guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
                    op(&repo)
                }
                None => op(&repo),
            };
            let _ = tx.send(AppEvent::Git(GitMsg::Done { project: id, desc, result, success, submitted }));
        });
    }

    fn git_op<F>(&mut self, desc: &str, success: Option<String>, commit: bool, op: F)
    where
        F: FnOnce(&Repo) -> git::GitResult<String> + Send + 'static,
    {
        self.spawn_git_op(desc, success, commit, GitLock::Project, op);
    }

    fn init_repo(&mut self) {
        let Some(project) = self.project() else { return };
        let id = project.id;
        let path = project.path.clone();
        let lock = project.write_lock.clone();
        let tx = self.tx.clone();
        self.busy += 1;
        thread::spawn(move || {
            let result = {
                let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                git::run(&path, &["init"], None).and_then(|o| {
                    if o.code == 0 { Ok(String::new()) } else { Err(String::from_utf8_lossy(&o.stderr).into_owned()) }
                })
            };
            let _ = tx.send(AppEvent::Git(GitMsg::Done {
                project: id,
                desc: i18n::tr("Initialisation").into(),
                result,
                success: Some(i18n::tr("Dépôt git initialisé").into()),
                submitted: None,
            }));
        });
    }

    fn open_document(&mut self, key: String, title: String, subtitle: String, load: Box<dyn FnOnce() -> git::GitResult<String> + Send>) {
        let Some(index) = self.active else { return };
        let project = &mut self.projects[index];
        let existing = project.tabs.iter().position(|t| matches!(t, Tab::Doc { key: k, .. } if *k == key));
        match existing {
            Some(i) => {
                project.active_tab = i;
                if let Tab::Doc { loading, .. } = &mut project.tabs[i] {
                    *loading = true;
                }
            }
            None => {
                project.tabs.push(Tab::Doc { key: key.clone(), title, subtitle, lines: Vec::new(), scroll: 0, loading: true, diff: None });
                project.active_tab = project.tabs.len() - 1;
            }
        }
        let id = project.id;
        let tx = self.tx.clone();
        let highlight = self.settings.syntax_highlight;
        thread::spawn(move || {
            // Analyse et coloration hors du fil de l'interface.
            let result = load().map(|text| Box::new(DiffDoc::new(&text, highlight)));
            let _ = tx.send(AppEvent::Git(GitMsg::Document { project: id, key, result }));
        });
        self.focus = Focus::Main;
        self.dirty = true;
    }

    fn open_change(&mut self, change: Change) {
        let Some(repo) = self.project().and_then(|p| p.repo.clone()) else { return };
        let name = Path::new(&change.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let label = match change.group {
            Group::Staged => i18n::trf("{name} (indexé)", &[("name", &name)]),
            Group::Untracked => i18n::trf("{name} (nouveau)", &[("name", &name)]),
            Group::Conflict => i18n::trf("{name} (conflit)", &[("name", &name)]),
            Group::Unstaged => name,
        };
        let key = format!("diff:{:?}:{}", change.group, change.path);
        let subtitle = format!("{} — {}", change.path, change.label());
        self.open_document(key, format!("Δ {label}"), subtitle, Box::new(move || repo.diff_change(&change)));
    }

    fn open_commit(&mut self, commit: Commit) {
        let Some(repo) = self.project().and_then(|p| p.repo.clone()) else { return };
        let short: String = commit.sha.chars().take(7).collect();
        let subject: String = commit.subject.chars().take(24).collect();
        let sha = commit.sha.clone();
        self.open_document(
            format!("commit:{sha}"),
            format!("● {short} {subject}"),
            format!("{short} · {} · {}", commit.author, util::relative_short(commit.date)),
            Box::new(move || repo.show_commit(&sha)),
        );
    }

    fn selected_change(&self) -> Option<Change> {
        self.project()?.status.as_ref()?.change(self.sel_change).cloned()
    }

    fn stage_toggle(&mut self, change: Change) {
        let paths = change.paths();
        if change.group == Group::Staged {
            self.git_op(i18n::tr("Retrait de l'index"), None, false, move |r| r.unstage(&paths).map(|_| String::new()));
        } else {
            self.git_op(i18n::tr("Indexation"), None, false, move |r| r.stage(&paths).map(|_| String::new()));
        }
    }

    fn ask_discard(&mut self, changes: Vec<Change>) {
        let changes: Vec<Change> = changes.into_iter().filter(|c| matches!(c.group, Group::Unstaged | Group::Untracked)).collect();
        if changes.is_empty() {
            self.toast(i18n::tr("Rien à annuler ici (fichier indexé : retire-le d'abord de l'index)"));
            return;
        }
        let untracked = changes.iter().filter(|c| c.group == Group::Untracked).count();
        let title = if changes.len() == 1 {
            i18n::trf("Annuler les modifications de « {name} » ?", &[("name", &changes[0].path)])
        } else {
            i18n::trf("Annuler les modifications de {n} fichiers ?", &[("n", &changes.len().to_string())])
        };
        let body = if untracked > 0 {
            // Mêmes phrases que la version GTK.
            i18n::tr_n(
                "Les modifications non indexées seront perdues. {n} fichier non suivi sera supprimé définitivement.",
                "Les modifications non indexées seront perdues. {n} fichiers non suivis seront supprimés définitivement.",
                untracked as u64,
                &[],
            )
        } else {
            i18n::tr("Les modifications non indexées seront perdues.").to_string()
        };
        self.set_modal(Modal::Confirm { title, body, action: Pending::Discard(changes) });
    }

    fn commit(&mut self, message: String, amend: bool, push: bool) {
        let Some(st) = self.project().and_then(|p| p.status.as_ref()) else { return };
        if !st.conflicts.is_empty() {
            self.toast(i18n::tr("Résous et indexe d'abord les conflits"));
            return;
        }
        if message.trim().is_empty() && !amend {
            self.toast(i18n::tr("Écris d'abord un message de commit (c)"));
            return;
        }
        let stage_all = st.staged.is_empty() && !amend;
        if stage_all && st.unstaged.is_empty() && st.untracked.is_empty() {
            self.toast(i18n::tr("Rien à committer"));
            return;
        }
        let success = match (amend, push) {
            (true, true) => i18n::tr("Commit modifié et poussé"),
            (true, false) => i18n::tr("Commit modifié"),
            (false, true) => i18n::tr("Commit créé et poussé"),
            (false, false) => i18n::tr("Commit créé"),
        };
        self.git_op(i18n::tr("Commit"), Some(success.into()), true, move |r| {
            let out = r.commit(&message, amend, stage_all)?;
            if push {
                r.push()?;
            }
            Ok(out)
        });
    }

    fn network(&mut self, label: &'static str, which: &'static str) {
        let label = i18n::tr(label);
        let lock = if matches!(which, "fetch" | "push") { GitLock::None } else { GitLock::Project };
        self.spawn_git_op(label, Some(i18n::trf("{op} terminé", &[("op", label)])), false, lock, move |r| match which {
            "fetch" => r.fetch(),
            "pull" => r.pull(),
            "push" => r.push(),
            _ => r.sync(),
        });
    }

    fn generate_message(&mut self) {
        if self.ai_busy {
            return;
        }
        if !self.ai_available {
            self.toast(i18n::tr("Claude Code (commande claude) introuvable"));
            return;
        }
        let Some(project) = self.project() else { return };
        let Some(repo) = project.repo.clone() else { return };
        let id = project.id;
        let submitted = project.draft.clone();
        let command = self.settings.commit_message_command.clone();
        let tx = self.tx.clone();
        self.ai_busy = true;
        self.toast(i18n::tr("Claude rédige le message…"));
        thread::spawn(move || {
            let result = git::generate_commit_message(&repo, command.as_deref());
            let _ = tx.send(AppEvent::Git(GitMsg::AiMessage { project: id, submitted, result }));
        });
    }

    fn open_branches(&mut self) {
        let Some(project) = self.project() else { return };
        let Some(repo) = project.repo.clone() else { return };
        let path = project.path.clone();
        let tx = self.tx.clone();
        self.set_modal(Modal::Branches { filter: TextInput::default(), list: Vec::new(), selected: 0, loading: true });
        thread::spawn(move || {
            let result = repo.branches();
            let _ = tx.send(AppEvent::Git(GitMsg::Branches { project: path, result }));
        });
        self.dirty = true;
    }

    fn open_message(&mut self, amend: bool) {
        let Some(project) = self.project() else { return };
        if project.repo.is_none() {
            if project.discovered {
                self.toast(i18n::tr("Ce dossier n'est pas un dépôt git"));
            } else {
                self.toast(i18n::tr("Lecture du dépôt…"));
            }
            return;
        }
        let draft = project.draft.clone();
        self.set_modal(Modal::Message { input: TextInput::new(&draft), amend });
        self.dirty = true;
    }

    // ------------------------------------------------------------------ //
    // Agents
    // ------------------------------------------------------------------ //

    pub fn agents_panel_visible(&self) -> bool {
        if !self.settings.agents {
            return false;
        }
        let now = util::now_secs();
        self.project().is_some_and(|p| !p.visible_agents(now).is_empty())
    }

    pub fn open_agent(&mut self, agent: Agent) {
        let Some(index) = self.active else { return };
        let project_path = self.projects[index].path.clone();
        let key = agent.key.clone();
        let existing = self.projects[index].tabs.iter().position(|t| matches!(t, Tab::Agent { key: k, .. } if *k == key));
        match existing {
            Some(i) => {
                self.projects[index].active_tab = i;
                if let Tab::Agent { agent: existing_agent, .. } = &mut self.projects[index].tabs[i] {
                    *existing_agent = agent;
                }
            }
            None => {
                let tailer = LogTailer::new(&agent);
                self.projects[index].tabs.push(Tab::Agent {
                    key: key.clone(),
                    agent,
                    entries: Vec::new(),
                    cache: ui::AgentRenderCache::default(),
                    prompts_expanded: false,
                    compact: false,
                    scroll: 0,
                    follow: true,
                    tailer,
                    inflight: false,
                    last_poll: {
                        let now = Instant::now();
                        now.checked_sub(AGENT_LOG_POLL).unwrap_or(now)
                    },
                    end_appended: false,
                });
                self.projects[index].active_tab = self.projects[index].tabs.len() - 1;
            }
        }
        self.poll_agent_tab(index, &project_path, &key);
        self.focus = Focus::Main;
        self.dirty = true;
    }

    pub fn request_stop_agent(&mut self, agent: Agent) {
        let pid = match agents::stop_target(&agent) {
            Ok(pid) => pid,
            Err(err) => {
                if matches!(err, agents::StopError::AlreadyFinished) {
                    self.stop_requests.remove(&agent.key);
                }
                self.toast(err.user_message());
                return;
            }
        };
        match agents::stop_decision(self.stop_requests.get(&agent.key).copied(), Instant::now()) {
            agents::StopDecision::AskTerm => {
                let pid_str = pid.to_string();
                self.set_modal(Modal::Confirm {
                    title: i18n::tr("Arrêter l'agent ?").into(),
                    body: i18n::trf(
                        "sidetty va envoyer un signal d'arrêt (SIGTERM) à « {name} » (PID {pid}).",
                        &[("name", &agent.name), ("pid", &pid_str)],
                    ),
                    action: Pending::StopAgent { agent, force: false },
                });
            }
            agents::StopDecision::AlreadyRequested => {
                self.toast(i18n::trf("Arrêt déjà demandé : {name}", &[("name", &agent.name)]));
            }
            agents::StopDecision::AskKill => {
                self.set_modal(Modal::Confirm {
                    title: i18n::tr("L'agent ne répond pas").into(),
                    body: i18n::trf("Forcer l'arrêt de « {name} » (SIGKILL) ?", &[("name", &agent.name)]),
                    action: Pending::StopAgent { agent, force: true },
                });
            }
        }
        self.dirty = true;
    }

    fn poll_agent_tab(&mut self, proj_index: usize, project_path: &Path, key: &str) {
        let Some(tab) = self.projects[proj_index]
            .tabs
            .iter_mut()
            .find(|t| matches!(t, Tab::Agent { key: k, .. } if k == key))
        else {
            return;
        };
        let Tab::Agent { agent, tailer, inflight, last_poll, end_appended, .. } = tab else {
            return;
        };
        if *inflight {
            return;
        }
        *inflight = true;
        *last_poll = Instant::now();
        // Un seul lecteur en vol, inutile de recopier une longue ligne incomplète.
        let partial = std::mem::take(&mut tailer.partial);
        let mut tailer_clone = tailer.clone();
        tailer_clone.partial = partial;
        let agent_clone = agent.clone();
        let eof_flush = !agent.state.is_active();
        let need_end = !agent.state.is_active() && !*end_appended;
        let project = project_path.to_path_buf();
        let key = key.to_string();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let chunk = tailer_clone.read_next(eof_flush);
            let end_entry = if need_end && !tailer_clone.has_more { agents::end_line(&agent_clone, util::now_secs()) } else { None };
            let _ = tx.send(AppEvent::Agents(AgentsMsg::LogChunk {
                project,
                key,
                reset: chunk.reset,
                entries: chunk.entries,
                tailer: tailer_clone,
                end_entry,
            }));
        });
    }

    fn start_agents_scan(&mut self, all_projects: bool) {
        if !self.settings.agents || self.agents_inflight || self.projects.is_empty() {
            return;
        }
        let targets: Vec<PathBuf> = if all_projects {
            agents::unique_projects(&self.projects.iter().map(|p| p.path.clone()).collect::<Vec<_>>())
        } else {
            match self.project() {
                Some(p) => vec![p.path.clone()],
                None => return,
            }
        };
        let all = agents::unique_projects(&self.projects.iter().map(|p| p.path.clone()).collect::<Vec<_>>());
        self.agents_inflight = true;
        let claude_dir = agents::claude_config_dir();
        let generic_dir = agents::agents_dir();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let by_project = agents::scan_all(&claude_dir, &generic_dir, &targets, &all, util::now_secs());
            let _ = tx.send(AppEvent::Agents(AgentsMsg::Scanned { by_project }));
        });
    }

    fn handle_agents(&mut self, msg: AgentsMsg) {
        match msg {
            AgentsMsg::Scanned { by_project } => {
                self.agents_inflight = false;
                let now = util::now_secs();
                let mut changed = false;
                for (path, list) in by_project {
                    let Some(index) = self.project_index(&path) else { continue };
                    let p = &mut self.projects[index];
                    if p.agents != list {
                        p.agents = list;
                        changed = true;
                    }
                    if agents::active_count(&p.agents) > 0 {
                        p.last_active_agent = Some(now);
                    }
                    // Nettoie la mémoire des demandes d'arrêt pour les agents terminés.
                    for agent in &p.agents {
                        if !agent.state.is_active() {
                            self.stop_requests.remove(&agent.key);
                        }
                    }
                    // Met à jour les métadonnées des onglets d'agent ouverts.
                    for tab in &mut p.tabs {
                        if let Tab::Agent { key, agent, entries, .. } = tab {
                            if let Some(fresh) = p.agents.iter().find(|a| &a.key == key) {
                                if agent != fresh {
                                    // L'état final peut arriver après la ligne de fin (processus vu
                                    // mort avant que le lanceur n'écrive son état) : on la corrige.
                                    if agent.state != fresh.state {
                                        agents::refresh_end_entry(entries, fresh, now);
                                    }
                                    *agent = fresh.clone();
                                    changed = true;
                                }
                            }
                        }
                    }
                }
                if let Some(p) = self.project() {
                    let n = p.visible_agents(now).len();
                    if self.sel_agent >= n {
                        self.sel_agent = n.saturating_sub(1);
                    }
                }
                if self.section == Section::Agents && !self.agents_panel_visible() {
                    self.leave_hidden_agents_section();
                    changed = true;
                }
                if changed {
                    self.dirty = true;
                }
            }
            AgentsMsg::LogChunk { project, key, reset, entries, tailer, end_entry } => {
                let Some(index) = self.project_index(&project) else { return };
                let height = self.hit.agent_log_area.map(|r| r.height as usize).unwrap_or(20);
                for tab in &mut self.projects[index].tabs {
                    if let Tab::Agent {
                        key: k,
                        agent,
                        entries: buf,
                        cache,
                        prompts_expanded,
                        compact,
                        scroll,
                        follow,
                        tailer: cur,
                        inflight,
                        end_appended,
                        ..
                    } = tab
                    {
                        if *k == key {
                            *inflight = false;
                            let model_changed = cur.detected_model != tailer.detected_model;
                            *cur = tailer;
                            if reset {
                                buf.clear();
                                cache.clear();
                                *end_appended = false;
                                *scroll = 0;
                            }
                            let start_idx = buf.len();
                            let had_new = !entries.is_empty() || (end_entry.is_some() && !*end_appended);
                            buf.extend(entries);
                            if let Some(end) = end_entry {
                                if !*end_appended {
                                    buf.push(end);
                                    *end_appended = true;
                                }
                            }
                            let removed = agents::prune_entries(buf);
                            if removed > 0 {
                                let w = cache.width;
                                if w > 0 {
                                    let anchor = if !*follow {
                                        Some(cache.top_entry_at(*scroll).saturating_sub(removed))
                                    } else {
                                        None
                                    };
                                    cache.rebuild(buf, agent.state, w, *prompts_expanded, *compact);
                                    let max = cache.lines.len().saturating_sub(height);
                                    if *follow {
                                        *scroll = max;
                                    } else if let Some(a) = anchor {
                                        *scroll = cache.entry_offsets.get(a).copied().unwrap_or(0).min(max);
                                    }
                                }
                            } else if cache.width > 0 && had_new {
                                if cache.entry_offsets.len() == start_idx {
                                    for entry in &buf[start_idx..] {
                                        cache.append_entry(entry, agent.state);
                                    }
                                } else {
                                    let w = cache.width;
                                    cache.rebuild(buf, agent.state, w, *prompts_expanded, *compact);
                                }
                            }
                            if *follow && cache.width > 0 {
                                *scroll = cache.lines.len().saturating_sub(height);
                            }
                            if reset || had_new || model_changed {
                                self.dirty = true;
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------ //
    // Fichiers, documents Markdown et colonne d'aperçu
    // ------------------------------------------------------------------ //

    pub fn set_git_tab(&mut self, tab: GitTab) {
        self.git_tab = tab;
        match tab {
            GitTab::Files => self.refresh_files_tree(),
            GitTab::Markdown => self.refresh_markdown_list(),
            GitTab::Changes => {}
        }
        self.dirty = true;
    }

    fn cycle_git_tab(&mut self, step: isize) {
        let order = [GitTab::Changes, GitTab::Files, GitTab::Markdown];
        let pos = order.iter().position(|t| *t == self.git_tab).unwrap_or(0) as isize;
        let next = order[(pos + step).rem_euclid(order.len() as isize) as usize];
        self.set_git_tab(next);
    }

    pub fn refresh_files_tree(&mut self) {
        let Some(index) = self.active else { return };
        if self.projects[index].files_inflight {
            return;
        }
        let path = self.projects[index].path.clone();
        let is_repo = self.projects[index].repo.is_some();
        let mut dirs: Vec<String> = vec![String::new()];
        dirs.extend(self.projects[index].expanded_dirs.iter().cloned());
        self.projects[index].files_inflight = true;
        self.last_files_poll = Instant::now();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let ignored = if is_repo { files::git_ignored(&path) } else { HashSet::new() };
            let mut listings = Vec::new();
            let mut removed_dirs = Vec::new();
            for rel_dir in dirs {
                if !rel_dir.is_empty() && !path.join(&rel_dir).is_dir() {
                    removed_dirs.push(rel_dir);
                    continue;
                }
                let listing = files::list_dir(&path, &rel_dir);
                listings.push((rel_dir, listing));
            }
            let _ = tx.send(AppEvent::Files(FilesMsg::TreeRefreshed {
                project: path,
                ignored,
                listings,
                removed_dirs,
            }));
        });
    }

    fn load_dir(&mut self, rel_dir: String) {
        let Some(project) = self.project() else { return };
        let path = project.path.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let listing = files::list_dir(&path, &rel_dir);
            let _ = tx.send(AppEvent::Files(FilesMsg::DirLoaded { project: path, rel_dir, listing }));
        });
    }

    pub fn refresh_markdown_list(&mut self) {
        let Some(index) = self.active else { return };
        if self.projects[index].md_inflight {
            return;
        }
        let path = self.projects[index].path.clone();
        let is_repo = self.projects[index].repo.is_some();
        self.projects[index].md_inflight = true;
        self.last_md_poll = Instant::now();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let items = files::list_markdown_files(&path, is_repo);
            let _ = tx.send(AppEvent::Files(FilesMsg::MarkdownListed { project: path, items }));
        });
    }

    pub fn open_preview(&mut self, rel_path: String) {
        self.open_preview_at(rel_path, None);
    }

    pub fn open_preview_at(&mut self, rel_path: String, line: Option<usize>) {
        let Some(index) = self.active else { return };
        let target = line.filter(|&l| l > 0);
        let project_path = self.projects[index].path.clone();
        let full_path = project_path.join(&rel_path);
        let same = self.projects[index].viewer.as_ref().is_some_and(|v| v.rel_path == rel_path);
        if same {
            if let Some(viewer) = self.projects[index].viewer.as_mut() {
                if target.is_some() {
                    viewer.target_line = target;
                    viewer.scroll_to_target = true;
                    viewer.at_bottom = false;
                    viewer.content_version += 1;
                } else if viewer.target_line.is_some() {
                    viewer.target_line = None;
                    viewer.scroll_to_target = false;
                    viewer.content_version += 1;
                }
            }
        } else {
            self.projects[index].viewer = Some(ViewerState::new(rel_path.clone(), full_path.clone(), target));
        }
        self.spawn_preview_load(index, project_path, rel_path, full_path);
        self.dirty = true;
    }

    fn spawn_preview_load(&mut self, index: usize, project_path: PathBuf, rel_path: String, full_path: PathBuf) {
        let Some(viewer) = self.projects[index].viewer.as_mut() else { return };
        if viewer.inflight {
            return;
        }
        viewer.inflight = true;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let stamp = files::file_stamp(&full_path);
            let data = files::read_preview(&full_path);
            let parsed = match &data {
                PreviewData::Text { text, is_markdown: true, .. } => Some(markdown::parse(text)),
                _ => None,
            };
            let _ = tx.send(AppEvent::Files(FilesMsg::PreviewLoaded {
                project: project_path,
                rel_path,
                data,
                parsed,
                stamp,
            }));
        });
    }

    pub fn close_viewer(&mut self) {
        if let Some(project) = self.project_mut() {
            project.viewer = None;
        }
        if self.focus == Focus::Viewer {
            self.focus = Focus::Main;
        }
        self.dirty = true;
    }

    fn handle_files(&mut self, msg: FilesMsg) {
        match msg {
            FilesMsg::TreeRefreshed { project, ignored, listings, removed_dirs } => {
                let Some(index) = self.project_index(&project) else { return };
                let p = &mut self.projects[index];
                p.files_inflight = false;
                p.ignored = ignored;
                for dead in &removed_dirs {
                    p.expanded_dirs.remove(dead);
                    p.dir_cache.remove(dead);
                }
                // Retire aussi les sous-dossiers d'un dossier disparu.
                if !removed_dirs.is_empty() {
                    p.expanded_dirs.retain(|d| !removed_dirs.iter().any(|r| d.starts_with(&format!("{r}/"))));
                    p.dir_cache.retain(|d, _| !removed_dirs.iter().any(|r| d.starts_with(&format!("{r}/"))));
                }
                for (rel_dir, listing) in listings {
                    p.dir_cache.insert(rel_dir, listing);
                }
                if Some(index) == self.active {
                    self.sync_file_selection();
                }
                self.dirty = true;
            }
            FilesMsg::DirLoaded { project, rel_dir, listing } => {
                let Some(index) = self.project_index(&project) else { return };
                self.projects[index].dir_cache.insert(rel_dir, listing);
                if Some(index) == self.active {
                    self.sync_file_selection();
                }
                self.dirty = true;
            }
            FilesMsg::MarkdownListed { project, items } => {
                let Some(index) = self.project_index(&project) else { return };
                self.projects[index].md_inflight = false;
                self.projects[index].md_files = items;
                self.projects[index].md_loaded = true;
                if Some(index) == self.active {
                    self.sync_md_selection();
                }
                self.dirty = true;
            }
            FilesMsg::PreviewLoaded { project, rel_path, data, parsed, stamp } => {
                let Some(index) = self.project_index(&project) else { return };
                let Some(viewer) = self.projects[index].viewer.as_mut() else { return };
                if viewer.rel_path != rel_path {
                    return;
                }
                viewer.inflight = false;
                viewer.loading = false;
                viewer.deleted = false;
                viewer.data = Some(data);
                viewer.parsed = parsed;
                viewer.last_stamp = stamp;
                viewer.content_version += 1;
                self.dirty = true;
            }
            FilesMsg::ProjectFilesListed { project, files } => {
                let Some(index) = self.project_index(&project) else { return };
                self.projects[index].project_files_inflight = false;
                self.projects[index].project_files = Some(files);
                if let Modal::QuickOpen { project: ref mp, ref filter, ref mut results, ref mut selected, ref mut loading } = self.modal {
                    if mp == &project {
                        let list = self.projects[index].project_files.as_deref().unwrap_or(&[]);
                        *results = fuzzy::rank(&filter.text, list, fuzzy::MAX_RESULTS);
                        *loading = false;
                        *selected = (*selected).min(results.len().saturating_sub(1));
                    }
                }
                self.dirty = true;
            }
            FilesMsg::ProjectSearchDone { project, id, query, regex, result } => {
                if let Modal::ProjectSearch {
                    project: ref mp,
                    ref mut matches,
                    ref mut matched_query,
                    ref mut matched_regex,
                    ref mut truncated,
                    ref mut timed_out,
                    ref mut error,
                    ref mut selected,
                    ref mut searching,
                    search_id,
                    ref mut cancel,
                    ..
                } = self.modal
                {
                    if mp == &project && search_id == id && !result.cancelled {
                        *matches = result.matches;
                        *matched_query = query;
                        *matched_regex = regex;
                        *truncated = result.truncated;
                        *timed_out = result.timed_out;
                        *error = result.error;
                        *selected = 0;
                        *searching = false;
                        *cancel = None;
                        self.dirty = true;
                    }
                }
            }
        }
    }

    fn open_project_file(&mut self, rel_path: String, line: Option<usize>, col: Option<usize>, alt: bool) {
        let Some(project) = self.project() else { return };
        let in_editor = (self.settings.path_links == PathLinks::Editor) ^ alt;
        if in_editor {
            let file = project.path.join(&rel_path).to_string_lossy().into_owned();
            self.open_in_editor(editor::Target { file, line, col });
        } else {
            self.open_preview_at(rel_path, line);
        }
    }

    fn rank_project_files(&self, project_path: &Path, query: &str) -> Vec<usize> {
        let Some(index) = self.project_index(project_path) else { return Vec::new() };
        let Some(files) = self.projects[index].project_files.as_deref() else { return Vec::new() };
        fuzzy::rank(query, files, fuzzy::MAX_RESULTS)
    }

    fn spawn_project_files_load(&mut self, index: usize) {
        if self.projects[index].project_files_inflight {
            return;
        }
        let path = self.projects[index].path.clone();
        let is_repo = self.projects[index].repo.is_some();
        self.projects[index].project_files_inflight = true;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let files = files::list_project_files(&path, is_repo);
            let _ = tx.send(AppEvent::Files(FilesMsg::ProjectFilesListed { project: path, files }));
        });
    }

    pub fn open_quick_open(&mut self) {
        let Some(index) = self.active else {
            self.toast(i18n::tr("Aucun projet ouvert"));
            return;
        };
        let path = self.projects[index].path.clone();
        let (results, loading) = if let Some(files) = self.projects[index].project_files.as_deref() {
            (fuzzy::rank("", files, fuzzy::MAX_RESULTS), false)
        } else {
            self.spawn_project_files_load(index);
            (Vec::new(), true)
        };
        self.set_modal(Modal::QuickOpen {
            project: path,
            filter: TextInput::default(),
            results,
            selected: 0,
            loading,
        });
        self.dirty = true;
    }

    pub fn open_project_search(&mut self) {
        let Some(project) = self.project() else {
            self.toast(i18n::tr("Aucun projet ouvert"));
            return;
        };
        let path = project.path.clone();
        let eng = search::engine(search::rg_available(), project.repo.is_some());
        self.set_modal(Modal::ProjectSearch {
            project: path,
            engine: eng,
            input: TextInput::default(),
            regex: false,
            matches: Vec::new(),
            matched_query: String::new(),
            matched_regex: false,
            truncated: false,
            timed_out: false,
            error: None,
            selected: 0,
            searching: false,
            pending_at: None,
            search_id: 0,
            cancel: None,
        });
        self.dirty = true;
    }

    fn spawn_project_search(&self, project: PathBuf, eng: SearchEngine, query: String, regex: bool, id: u64) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = search::run_search(&project, eng, &query, regex, &cancel_bg);
            let _ = tx.send(AppEvent::Files(FilesMsg::ProjectSearchDone {
                project,
                id,
                query,
                regex,
                result,
            }));
        });
        cancel
    }

    fn sync_file_selection(&mut self) {
        let rows = self.project().map(|p| p.tree_rows()).unwrap_or_default();
        if rows.is_empty() {
            self.sel_file = 0;
            self.sel_file_path = None;
            return;
        }
        if let Some(target) = self.sel_file_path.as_deref() {
            if let Some(pos) = rows.iter().position(|r| r.key_path() == Some(target)) {
                self.sel_file = pos;
                return;
            }
        }
        self.sel_file = self.sel_file.min(rows.len() - 1);
        self.sel_file_path = rows[self.sel_file].key_path().map(String::from);
    }

    fn sync_md_selection(&mut self) {
        let Some(project) = self.project() else { return };
        let rows = project.md_rows();
        if rows.is_empty() {
            self.sel_md = 0;
            self.sel_md_path = None;
            return;
        }
        let keys: Vec<String> = rows.iter().map(|r| r.key(&project.md_files)).collect();
        let found = self.sel_md_path.as_deref().and_then(|target| {
            keys.iter().position(|k| k == target).or_else(|| {
                // Fichier d'un dossier fermé : on garde son dossier.
                let dir = format!("{}/", target.rsplit_once('/').map(|(d, _)| d).unwrap_or(""));
                keys.iter().position(|k| *k == dir)
            })
        });
        self.sel_md = found.unwrap_or(self.sel_md).min(rows.len() - 1);
        self.sel_md_path = Some(keys[self.sel_md].clone());
    }

    /// Ouvre ou ferme un dossier de l'onglet Markdown (et le sélectionne).
    fn set_md_dir_expanded(&mut self, dir: &str, open: bool) {
        if let Some(project) = self.project_mut() {
            if open {
                project.md_expanded.insert(dir.to_string());
            } else {
                project.md_expanded.remove(dir);
            }
        }
        self.sel_md_path = Some(format!("{dir}/"));
        self.sync_md_selection();
        self.dirty = true;
    }

    /// Flèches droite / gauche dans l'onglet Markdown : ouvrir le dossier, le fermer, ou
    /// remonter d'un fichier à son dossier fermé.
    fn md_expand_or_collapse(&mut self, open: bool) {
        let Some(project) = self.project() else { return };
        let target = match project.md_rows().get(self.sel_md) {
            Some(MdRow::Dir { dir, expanded, .. }) if *expanded != open => Some(dir.clone()),
            Some(MdRow::File(i)) if !open => Some(project.md_files[*i].dir.clone()),
            _ => None,
        };
        if let Some(dir) = target {
            self.set_md_dir_expanded(&dir, open);
        }
    }

    fn activate_file_row(&mut self, idx: usize) {
        let rows = self.project().map(|p| p.tree_rows()).unwrap_or_default();
        let Some(row) = rows.get(idx) else { return };
        let TreeRowKind::Entry(entry) = &row.kind else { return };
        if entry.can_expand() {
            let rel = entry.rel_path.clone();
            let mut need_load = false;
            if let Some(p) = self.project_mut() {
                if !p.expanded_dirs.remove(&rel) {
                    p.expanded_dirs.insert(rel.clone());
                    need_load = !p.dir_cache.contains_key(&rel);
                }
            }
            if need_load {
                self.load_dir(rel);
            }
            self.dirty = true;
        } else if !entry.is_dir {
            self.open_preview(entry.rel_path.clone());
        }
    }

    fn expand_selected_dir(&mut self) {
        let rows = self.project().map(|p| p.tree_rows()).unwrap_or_default();
        let Some(row) = rows.get(self.sel_file) else { return };
        let TreeRowKind::Entry(entry) = &row.kind else { return };
        if !entry.can_expand() {
            return;
        }
        let rel = entry.rel_path.clone();
        let already = self.project().is_some_and(|p| p.expanded_dirs.contains(&rel));
        if already {
            if let Some(next) = rows.get(self.sel_file + 1) {
                if next.depth > row.depth {
                    self.sel_file += 1;
                    self.sel_file_path = next.key_path().map(String::from);
                    self.dirty = true;
                }
            }
        } else {
            let mut need_load = false;
            if let Some(p) = self.project_mut() {
                p.expanded_dirs.insert(rel.clone());
                need_load = !p.dir_cache.contains_key(&rel);
            }
            if need_load {
                self.load_dir(rel);
            }
            self.dirty = true;
        }
    }

    fn collapse_or_parent_dir(&mut self) {
        let rows = self.project().map(|p| p.tree_rows()).unwrap_or_default();
        let Some(row) = rows.get(self.sel_file) else { return };
        if let TreeRowKind::Entry(entry) = &row.kind {
            if entry.can_expand() && self.project().is_some_and(|p| p.expanded_dirs.contains(&entry.rel_path)) {
                let rel = entry.rel_path.clone();
                if let Some(p) = self.project_mut() {
                    p.expanded_dirs.remove(&rel);
                }
                self.dirty = true;
                return;
            }
        }
        if !row.parent_dir.is_empty() {
            let parent = row.parent_dir.clone();
            if let Some(pos) = rows.iter().position(|r| r.key_path() == Some(parent.as_str())) {
                self.sel_file = pos;
                self.sel_file_path = Some(parent);
                self.dirty = true;
            }
        }
    }

    /// Ligne de l'onglet Markdown : un dossier s'ouvre ou se ferme, un fichier s'affiche.
    fn activate_md_row(&mut self, idx: usize) {
        let Some(project) = self.project() else { return };
        match project.md_rows().get(idx) {
            Some(MdRow::Dir { dir, expanded, .. }) => {
                let (dir, open) = (dir.clone(), !*expanded);
                self.set_md_dir_expanded(&dir, open);
            }
            Some(MdRow::File(i)) => {
                let rel_path = project.md_files[*i].rel_path.clone();
                self.open_preview(rel_path);
            }
            None => {}
        }
    }

    /// Fichier de la ligne `idx` de l'onglet Markdown (rien pour un dossier).
    fn md_file_at(&self, idx: usize) -> Option<PathBuf> {
        let project = self.project()?;
        match project.md_rows().get(idx)? {
            MdRow::File(i) => Some(project.path.join(&project.md_files[*i].rel_path)),
            MdRow::Dir { .. } => None,
        }
    }

    fn handle_viewer_key(&mut self, key: KeyEvent) {
        let height = self.hit.viewer_content.map(|r| r.height as usize).unwrap_or(20);
        let Some(viewer) = self.project_mut().and_then(|p| p.viewer.as_mut()) else {
            self.focus = Focus::Main;
            return;
        };
        let max = viewer.cached_lines.len().saturating_sub(height);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                viewer.scroll = (viewer.scroll + 1).min(max);
                viewer.at_bottom = viewer.scroll >= max;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                viewer.scroll = viewer.scroll.saturating_sub(1);
                viewer.at_bottom = viewer.scroll >= max;
            }
            KeyCode::PageDown | KeyCode::Char(' ') => {
                viewer.scroll = (viewer.scroll + height.saturating_sub(2)).min(max);
                viewer.at_bottom = viewer.scroll >= max;
            }
            KeyCode::PageUp => {
                viewer.scroll = viewer.scroll.saturating_sub(height.saturating_sub(2));
                viewer.at_bottom = viewer.scroll >= max;
            }
            KeyCode::Home | KeyCode::Char('g') => {
                viewer.scroll = 0;
                viewer.at_bottom = max == 0;
            }
            KeyCode::End | KeyCode::Char('G') => {
                viewer.scroll = max;
                viewer.at_bottom = true;
            }
            KeyCode::Char('e') => self.open_viewer_in_editor(),
            KeyCode::Esc | KeyCode::Char('q') => self.close_viewer(),
            _ => {}
        }
    }

    // ------------------------------------------------------------------ //
    // Boucle : événements reçus
    // ------------------------------------------------------------------ //

    pub fn handle(&mut self, event: AppEvent) {
        match event {
            AppEvent::Input(ev) => self.handle_input(ev),
            AppEvent::InputClosed => {
                self.quit = true;
                return;
            }
            AppEvent::Term(id, ev) => self.handle_term(id, ev),
            AppEvent::NestedLaunch(req, stream) => self.nested_launch(req, stream),
            AppEvent::UpdateChecked(release) => self.update_checked(release),
            AppEvent::NotificationClicked(path) => {
                if let Some(index) = self.project_index(&path) {
                    self.activate(index);
                    self.focus = Focus::Main;
                    self.request_window(WindowRequest::Focus);
                }
            }
            AppEvent::Git(msg) => self.handle_git(msg),
            AppEvent::Agents(msg) => self.handle_agents(msg),
            AppEvent::Files(msg) => self.handle_files(msg),
            AppEvent::PaneWrite(id, bytes) => {
                if let Some(pane) = self.panes.get(&id) {
                    pane.write(bytes);
                }
            }
            AppEvent::OpenEditor { project, target } => {
                if self.project().is_some_and(|p| p.path == project) {
                    self.open_in_editor(target);
                }
            }
            AppEvent::HelixProgress(dl_id, progress) => {
                if let Some(dl) = self.helix_dl.as_mut().filter(|d| d.id == dl_id) {
                    dl.progress = progress;
                    self.dirty = true;
                }
            }
            AppEvent::HelixDownloaded(dl_id, result) => {
                if !self.helix_dl.as_ref().is_some_and(|d| d.id == dl_id) {
                    return;
                }
                let cancelled = self.helix_dl.as_ref().is_some_and(|d| d.cancel.load(Ordering::Relaxed));
                let shown = matches!(self.modal, Modal::HelixDownload);
                match result {
                    Ok(_) => {
                        self.helix_dl = None;
                        if shown {
                            self.modal = Modal::None;
                        }
                        self.toast(i18n::tr("Helix est prêt : téléchargé et installé par sidetty."));
                        if let Some((target, preview)) = self.pending_editor_target.take() {
                            self.open_in_editor_from(target, preview);
                        }
                    }
                    Err(_) if cancelled => {
                        self.helix_dl = None;
                        self.pending_editor_target = None;
                        self.toast(i18n::tr("Téléchargement de Helix annulé."));
                    }
                    Err(e) if shown => {
                        // La fenêtre est ouverte : l'erreur s'y affiche, avec « Réessayer ».
                        if let Some(dl) = self.helix_dl.as_mut() {
                            dl.error = Some(e);
                        }
                    }
                    Err(e) => {
                        self.helix_dl = None;
                        self.pending_editor_target = None;
                        self.toast_error(e);
                    }
                }
                self.dirty = true;
            }
        }
        self.sync_pane_focus();
    }

    fn handle_term(&mut self, id: PaneId, event: TermEvent) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        match event {
            TermEvent::Wakeup => {
                pane.pending.store(false, std::sync::atomic::Ordering::Release);
                pane.last_output = Instant::now();
                if let Some(path) = self.pane_project.get(&id) {
                    if let Some(index) = self.project_index(path) {
                        let now = Instant::now();
                        let project = &mut self.projects[index];
                        project.last_output = now;
                        if Some(index) == self.active {
                            self.dirty = true;
                        } else if project.activity != Activity::Bell && project.activity != Activity::Running {
                            project.activity = Activity::Running;
                            self.dirty = true;
                        }
                        // Un terminal qui écrit, c'est souvent un fichier qui change.
                        if project.refresh_due.is_none() {
                            self.request_refresh(index, Duration::from_secs(2), true);
                        }
                    }
                }
                // Le texte a pu défiler sous la souris : le lien souligné est recalculé.
                if let Some((hover_id, col, row)) = self.hover_cell.filter(|(pid, _, _)| *pid == id) {
                    self.hover_cell = None;
                    self.update_hover_link(hover_id, col, row);
                }
            }
            TermEvent::Title(title) => {
                pane.set_title(title);
                self.dirty = true;
            }
            TermEvent::ResetTitle => {
                pane.program_title = None;
                self.dirty = true;
            }
            TermEvent::PtyWrite(text) => pane.write(text.into_bytes()),
            TermEvent::ColorRequest(index, format) => {
                let rgb = match self.theme.as_ref().and_then(|t| t.color_for_index(index)) {
                    Some((r, g, b)) => Rgb { r, g, b },
                    None => default_color(index),
                };
                pane.write(format(rgb).into_bytes());
            }
            TermEvent::TextAreaSizeRequest(format) => {
                let (cell_width, cell_height) = self.cell_px;
                let size = WindowSize { num_lines: pane.size.lines as u16, num_cols: pane.size.cols as u16, cell_width, cell_height };
                pane.write(format(size).into_bytes());
            }
            TermEvent::ClipboardStore(_, text) => util::copy_to_clipboard(&text, &mut self.clipboard),
            TermEvent::Bell => {
                let Some(index) = self.pane_project.get(&id).and_then(|path| self.project_index(path)) else { return };
                if self.focused_window && self.active == Some(index) {
                    return;
                }
                self.projects[index].activity = Activity::Bell;
                self.alert(index, i18n::tr("Un terminal demande ton attention.").into(), true);
                self.dirty = true;
            }
            TermEvent::ChildExit(_) | TermEvent::Exit => {
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.exited = true;
                }
                self.close_pane(id, false);
            }
            _ => {}
        }
    }

    fn handle_git(&mut self, msg: GitMsg) {
        self.dirty = true;
        match msg {
            GitMsg::Status { project, repo, status, worktrees, branches, cost } => {
                let Some(index) = self.open_project_index(project) else { return };
                if self.projects[index].branches != branches {
                    let selected = self.selected_project_row();
                    self.projects[index].branches = branches;
                    self.restore_project_row(selected);
                }
                let worktree_of = repo.as_ref().and_then(|r| r.worktree_of.clone());
                if self.projects[index].worktree_of != worktree_of {
                    // Le projet rejoint (ou quitte) le groupe de son dépôt : la liste change de
                    // lignes, la sélection doit rester sur la même ligne.
                    let selected = self.selected_project_row();
                    self.projects[index].worktree_of = worktree_of;
                    self.reveal_active_project();
                    self.restore_project_row(selected.or_else(|| self.active.map(ProjectRow::Project)));
                }
                let p = &mut self.projects[index];
                p.inflight = false;
                p.discovered = true;
                p.repo = repo;
                p.next_auto = Instant::now() + (cost * 6).min(Duration::from_secs(30));
                match status {
                    Some(Ok(st)) => p.status = Some(st),
                    Some(Err(_)) => {
                        p.status = None;
                        p.repo = None; // nouvelle découverte la prochaine fois
                    }
                    None => p.status = None,
                }
                // Correspondance calculée une fois par état git, pas à chaque image.
                (p.file_status, p.dirty_dirs) = match (&p.repo, &p.status) {
                    (Some(repo), Some(st)) => files::git_status_maps(&p.path, &repo.root, st),
                    _ => Default::default(),
                };
                // Invalide le cache de l'ouverture rapide dès que l'état git du projet change.
                let new_sig = git_status_sig(p.repo.as_ref(), p.status.as_ref());
                if p.git_status_sig != Some(new_sig) {
                    p.project_files = None;
                    p.git_status_sig = Some(new_sig);
                }
                if p.again {
                    p.again = false;
                    self.request_refresh(index, Duration::from_millis(100), false);
                }
                if Some(index) == self.active {
                    let n = self.projects[index].change_count();
                    if self.sel_change >= n {
                        self.sel_change = n.saturating_sub(1);
                    }
                    self.reload_graph(false);
                }
                if let Some(found) = worktrees {
                    let path = self.projects[index].path.clone();
                    self.sync_discovered_worktrees(&path, &found);
                }
            }
            GitMsg::Log { project, key, rows, count } => {
                let Some(index) = self.open_project_index(project) else { return };
                let p = &mut self.projects[index];
                if p.graph_key.as_ref() != Some(&key) {
                    return; // résultat périmé
                }
                p.graph_has_more = count >= p.graph_limit;
                p.graph = rows;
                if self.active == Some(index) && self.sel_commit >= p.graph.len() {
                    self.sel_commit = p.graph.len().saturating_sub(1);
                }
            }
            GitMsg::Done { project, desc, result, success, submitted } => {
                self.busy = self.busy.saturating_sub(1);
                let index = self.open_project_index(project);
                match result {
                    Ok(_) => {
                        if let (Some(i), Some(submitted)) = (index, submitted) {
                            if self.projects[i].draft == submitted {
                                self.projects[i].draft.clear();
                            }
                        }
                        if let Some(msg) = success {
                            self.toast(msg);
                        }
                    }
                    Err(e) => self.error(&i18n::trf("{op} : échec", &[("op", &desc)]), &e),
                }
                if let Some(i) = index {
                    self.request_refresh(i, Duration::ZERO, false);
                }
            }
            GitMsg::Branches { project, result } => {
                if self.project().map(|p| p.path != project).unwrap_or(true) {
                    return;
                }
                match result {
                    Ok(branches) => match &mut self.modal {
                        Modal::Branches { list, loading, .. } => {
                            *list = branches;
                            *loading = false;
                        }
                        Modal::NewWorktree { branch, folder, folder_edited, main_repo, branches: list, loading, .. } => {
                            *list = branches;
                            *loading = false;
                            if !*folder_edited {
                                let text = default_worktree_folder_text(main_repo, &branch.text, list);
                                *folder = TextInput::new(&text);
                            }
                        }
                        _ => {}
                    },
                    Err(e) => self.error(i18n::tr("Branches"), &e),
                }
            }
            GitMsg::Document { project, key, result } => {
                let Some(index) = self.open_project_index(project) else { return };
                let tab = self.projects[index].tabs.iter_mut().find(|t| matches!(t, Tab::Doc { key: k, .. } if *k == key));
                if let Some(Tab::Doc { lines, loading, scroll, diff, .. }) = tab {
                    *loading = false;
                    match result {
                        // Les lignes sont calculées à l'affichage, selon la largeur.
                        Ok(doc) => {
                            *diff = Some(doc);
                            lines.clear();
                        }
                        Err(e) => {
                            *diff = None;
                            *lines = vec![Line::from(i18n::trf("Impossible d'afficher le diff : {err}", &[("err", &e)]))];
                            *scroll = 0;
                        }
                    }
                }
            }
            GitMsg::AiMessage { project, submitted, result } => {
                self.ai_busy = false;
                let Some(index) = self.open_project_index(project) else { return };
                let active = self.active == Some(index);
                match result {
                    Ok(text) => {
                        let editing = active && matches!(&self.modal, Modal::Message { input, .. } if input.text != submitted);
                        if editing || self.projects[index].draft != submitted {
                            if active {
                                self.toast(i18n::tr("Brouillon modifié, message généré ignoré."));
                            }
                            return;
                        }
                        self.projects[index].draft = text.clone();
                        if !active {
                            return;
                        }
                        match &mut self.modal {
                            Modal::Message { input, .. } => *input = TextInput::new(&text),
                            Modal::None => self.set_modal(Modal::Message { input: TextInput::new(&text), amend: false }),
                            _ => return,
                        }
                        self.toast(i18n::tr("Message généré : Entrée pour valider le commit"));
                    }
                    Err(e) => self.error(i18n::tr("Génération du message"), &e),
                }
            }
            GitMsg::CommitLookup { project, sha, commit } => {
                if self.project().is_some_and(|p| p.path == project) {
                    match commit {
                        Some(c) => self.open_commit(c),
                        None => self.toast(i18n::trf("Commit introuvable : {sha}", &[("sha", &sha)])),
                    }
                }
            }
            GitMsg::Worktrees { project, main_repo, result } => {
                if self.project().map(|p| p.path != project).unwrap_or(true) {
                    return;
                }
                match result {
                    Ok(worktrees) => {
                        let open_paths: Vec<PathBuf> = self.projects.iter().map(|p| p.path.clone()).collect();
                        let filtered = worktree::filter_openable_worktrees(worktrees, &main_repo, &open_paths);
                        if let Modal::OpenWorktree { list, selected, loading, .. } = &mut self.modal {
                            *list = filtered;
                            *selected = 0;
                            *loading = false;
                        }
                    }
                    Err(e) => {
                        self.modal = Modal::None;
                        self.error(i18n::tr("Ouvrir un worktree"), &e);
                    }
                }
            }
            GitMsg::WorktreeAdded { project, main_repo, folder, result } => {
                self.busy = self.busy.saturating_sub(1);
                match result {
                    Ok(_) => {
                        if let Some(i) = self.open_project_index(project) {
                            let activate = self.active == Some(i) && matches!(self.modal, Modal::None);
                            let prefill = self.settings.worktree_prefill.clone();
                            self.request_refresh(i, Duration::ZERO, false);
                            self.add_worktree_project(&folder, Some(&main_repo), prefill.as_deref(), activate);
                            if activate {
                                self.focus = Focus::Main;
                            }
                        }
                        self.toast(i18n::trf("Worktree créé : {path}", &[("path", &util::shorten_home(&folder))]));
                    }
                    Err(e) => self.error(&i18n::trf("{op} : échec", &[("op", i18n::tr("Nouveau worktree"))]), &worktree::error_body(&e)),
                }
            }
            GitMsg::WorktreeRemoved { project, main_repo, name, result } => {
                self.busy = self.busy.saturating_sub(1);
                match result {
                    Ok(_) => {
                        if let Some(i) = self.open_project_index(project) {
                            let path = self.projects[i].path.clone();
                            self.remove_project(&path);
                        }
                        if let Some(i) = self.project_index(&main_repo) {
                            self.request_refresh(i, Duration::ZERO, false);
                        }
                        self.toast(i18n::trf("Worktree supprimé : {name}", &[("name", &name)]));
                    }
                    Err(e) => {
                        self.error(&i18n::trf("{op} : échec", &[("op", i18n::tr("Suppression du worktree"))]), &worktree::error_body(&e));
                        if let Some(i) = self.open_project_index(project) {
                            self.request_refresh(i, Duration::ZERO, false);
                        }
                    }
                }
            }
        }
    }

    /// Appelé régulièrement : rafraîchissements git, pastilles d'activité, messages.
    pub fn tick(&mut self) {
        let now = Instant::now();
        if matches!(self.modal, Modal::None) {
            if let Some((req, stream)) = self.nested_queue.pop_front() {
                self.nested_launch(req, stream);
            }
        }
        if self.update.last_check.is_some_and(|t| now.duration_since(t).as_secs() >= update::CHECK_INTERVAL as u64) {
            self.start_update_check();
        }
        if let Modal::Setup(setup) = &self.modal {
            if setup.is_logo_animating(now) {
                self.dirty = true;
            }
        }
        // Déclenchement différé (250 ms) de la recherche dans le projet.
        let due_search = match &self.modal {
            Modal::ProjectSearch { project, engine: Some(eng), input, regex, pending_at: Some(due), search_id, .. }
                if now >= *due =>
            {
                Some((project.clone(), *eng, input.text.clone(), *regex, *search_id))
            }
            _ => None,
        };
        if let Some((project, eng, query, regex, id)) = due_search {
            if let Modal::ProjectSearch { ref mut pending_at, ref mut cancel, ref mut searching, .. } = self.modal {
                *pending_at = None;
                if let Some(prev) = cancel.take() {
                    prev.store(true, Ordering::Relaxed);
                }
                if query.chars().count() >= PROJECT_SEARCH_MIN_CHARS {
                    *searching = true;
                    let c = self.spawn_project_search(project, eng, query, regex, id);
                    if let Modal::ProjectSearch { ref mut cancel, .. } = self.modal {
                        *cancel = Some(c);
                    }
                } else {
                    *searching = false;
                }
                self.dirty = true;
            }
        }
        // Surveillance légère de .git sans dépendance : git met à jour index, HEAD et
        // refs par renommage de fichiers .lock, ce qui modifie le mtime des dossiers.
        if now.duration_since(self.last_git_watch) >= GIT_WATCH_INTERVAL {
            self.last_git_watch = now;
            if let Some(index) = self.active {
                if let Some(git_dir) = self.projects[index].repo.as_ref().map(|r| r.git_dir.clone()) {
                    let (m1, m2) = git_dir_mtimes(&git_dir);
                    let current = (git_dir, m1, m2);
                    if let Some(prev) = &self.git_watch_state {
                        if prev.0 == current.0 && (prev.1 != current.1 || prev.2 != current.2) {
                            self.request_refresh(index, Duration::from_millis(300), true);
                        }
                    }
                    self.git_watch_state = Some(current);
                } else {
                    self.git_watch_state = None;
                }
            } else {
                self.git_watch_state = None;
            }
        }
        if let Some(index) = self.active {
            let p = &self.projects[index];
            if self.focused_window && p.refresh_due.is_none() && !p.inflight && now.duration_since(p.last_poll) >= self.settings.poll_interval {
                self.request_refresh(index, Duration::ZERO, true);
            }
        }
        if self.focused_window && now.duration_since(self.last_others_poll) >= POLL_OTHERS {
            self.last_others_poll = now;
            for i in 0..self.projects.len() {
                if Some(i) != self.active {
                    self.request_refresh(i, Duration::ZERO, true);
                }
            }
        }
        // Les indicateurs changent bien moins vite que le texte du terminal.
        if now.duration_since(self.last_activity_frame) >= Duration::from_millis(120) {
            self.last_activity_frame = now;
            if self.projects.iter().any(|p| p.activity == Activity::Running)
                || self.panes.values().any(|p| now.duration_since(p.last_output) < crate::terminal::pane::BUSY_WINDOW + Duration::from_millis(400))
            {
                self.dirty = true;
            }
        }
        for i in 0..self.projects.len() {
            if self.projects[i].refresh_due.is_some_and(|due| due <= now) {
                self.start_refresh(i);
            }
            let p = &mut self.projects[i];
            if p.activity == Activity::Running && now.duration_since(p.last_output) > QUIET_AFTER {
                p.activity = Activity::Done;
                self.dirty = true;
            }
        }
        if let Some((_, error, at)) = &self.toast {
            let ttl = if *error { 8 } else { 4 };
            if now.duration_since(*at) > Duration::from_secs(ttl) {
                self.toast = None;
                self.dirty = true;
            }
        }
        // Balayage des agents (1 s pour le projet actif, 5 s pour tous les projets) et nettoyage horaire.
        if self.settings.agents {
            if now.duration_since(self.last_agents_cleanup) >= AGENTS_CLEANUP_INTERVAL {
                self.last_agents_cleanup = now;
                let dir = agents::agents_dir();
                let retention = self.settings.agents_retention_days;
                thread::spawn(move || {
                    agents::cleanup_agents(&dir, retention, util::now_secs());
                });
            }
            if !self.agents_inflight {
                if now.duration_since(self.last_agents_all_poll) >= AGENTS_POLL_ALL {
                    self.last_agents_all_poll = now;
                    self.last_agents_poll = now;
                    self.start_agents_scan(true);
                } else if now.duration_since(self.last_agents_poll) >= AGENTS_POLL_ACTIVE {
                    self.last_agents_poll = now;
                    self.start_agents_scan(false);
                }
            }
            // Animation de l'indicateur du carré des agents et disparition après 30 s de grâce.
            if let Some(p) = self.project() {
                if p.active_agents_count() > 0 {
                    if now.duration_since(self.last_agents_anim) >= AGENTS_ANIM {
                        self.last_agents_anim = now;
                        self.dirty = true;
                    }
                } else if p.last_active_agent.is_some() {
                    let unix_now = util::now_secs();
                    if p.last_active_agent.is_some_and(|t| unix_now - t >= agents::GRACE_SECS) {
                        if let Some(p_mut) = self.project_mut() {
                            p_mut.last_active_agent = None;
                        }
                        if self.section == Section::Agents {
                            self.leave_hidden_agents_section();
                        }
                        self.dirty = true;
                    }
                }
            }
            // Lecture incrémentale des journaux uniquement pour les onglets d'agent ouverts.
            let mut due_tabs: Vec<(usize, PathBuf, String)> = Vec::new();
            for (idx, p) in self.projects.iter().enumerate() {
                for tab in &p.tabs {
                    if let Tab::Agent { key, agent, tailer, inflight, last_poll, end_appended, .. } = tab {
                        if !*inflight
                            && now.duration_since(*last_poll) >= AGENT_LOG_POLL
                            && (!tailer.initialized || agent.state.is_active() || !*end_appended)
                        {
                            due_tabs.push((idx, p.path.clone(), key.clone()));
                        }
                    }
                }
            }
            for (idx, path, key) in due_tabs {
                self.poll_agent_tab(idx, &path, &key);
            }
        }
        // Actualisation périodique (3 s) des onglets Fichiers et Markdown quand ils sont visibles.
        if self.focused_window && !self.sidebar_collapsed && !self.collapsed_cards.contains(&Card::Git) {
            if let Some(index) = self.active {
                match self.git_tab {
                    GitTab::Files
                        if !self.projects[index].files_inflight && now.duration_since(self.last_files_poll) >= FILES_POLL_INTERVAL =>
                    {
                        self.refresh_files_tree();
                    }
                    GitTab::Markdown
                        if !self.projects[index].md_inflight && now.duration_since(self.last_md_poll) >= FILES_POLL_INTERVAL =>
                    {
                        self.refresh_markdown_list();
                    }
                    _ => {}
                }
            }
        }
        if now.duration_since(self.last_cmd_watch) >= CMD_WATCH_INTERVAL {
            self.last_cmd_watch = now;
            self.poll_command_watches(now);
        }
        // Rechargement automatique de la colonne d'aperçu (vérification légère toutes les secondes).
        if now.duration_since(self.last_viewer_check) >= VIEWER_CHECK_INTERVAL {
            self.last_viewer_check = now;
            if let Some(index) = self.active {
                let check = self.projects[index].viewer.as_ref().map(|v| {
                    (v.rel_path.clone(), v.full_path.clone(), v.last_stamp, v.deleted, v.inflight, v.loading)
                });
                if let Some((rel_path, full_path, last_stamp, was_deleted, inflight, loading)) = check {
                    if !inflight && !loading {
                        match files::file_stamp(&full_path) {
                            None => {
                                if !was_deleted {
                                    if let Some(v) = self.projects[index].viewer.as_mut() {
                                        v.deleted = true;
                                    }
                                    self.dirty = true;
                                }
                            }
                            Some(stamp) => {
                                if was_deleted || last_stamp != Some(stamp) {
                                    let project_path = self.projects[index].path.clone();
                                    self.spawn_preview_load(index, project_path, rel_path, full_path);
                                }
                            }
                        }
                    }
                }
            }
        }
        self.sync_pane_focus();
    }

    // ------------------------------------------------------------------ //
    // Clavier
    // ------------------------------------------------------------------ //

    fn handle_input(&mut self, event: Event) {
        let was_dirty = self.dirty;
        self.dirty = true;
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press || key.kind == KeyEventKind::Repeat => self.handle_key(key),
            Event::Mouse(mouse) => {
                if mouse.kind == MouseEventKind::Moved {
                    self.dirty = was_dirty; // un simple survol ne redessine rien
                }
                self.handle_mouse(mouse)
            }
            Event::Paste(text) => self.handle_paste(&text),
            Event::FocusGained => {
                self.focused_window = true;
                self.clear_active_tab_done();
                if let Some(i) = self.active {
                    self.projects[i].activity = Activity::None;
                    self.projects[i].last_alert = None;
                    util::withdraw_desktop_notification(&self.projects[i].path);
                    self.request_refresh(i, Duration::ZERO, false);
                }
            }
            Event::FocusLost => {
                self.focused_window = false;
                self.drag = None;
                self.selecting = None;
                if let Some(sel) = &mut self.text_selection {
                    sel.dragging = false;
                }
                self.mouse_target = None;
            }
            _ => {}
        }
    }

    fn handle_paste(&mut self, text: &str) {
        let single_line = |s: &str| s.replace(['\r', '\n'], " ");
        match &mut self.modal {
            Modal::Message { input, .. } => {
                let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                input.insert_str(&normalized);
            }
            Modal::AddProject { input } => {
                let cleaned = single_line(text);
                input.insert_str(cleaned.trim());
            }
            Modal::NewWorktree { branch, folder, folder_edited, focus, main_repo, branches, selected, .. } => {
                let cleaned = single_line(text);
                let cleaned = cleaned.trim();
                match focus {
                    WorktreeField::Branch => {
                        branch.insert_str(cleaned);
                        *selected = 0;
                        if !*folder_edited {
                            let f = default_worktree_folder_text(main_repo, &branch.text, branches);
                            *folder = TextInput::new(&f);
                        }
                    }
                    WorktreeField::Folder => {
                        folder.insert_str(cleaned);
                        *folder_edited = true;
                    }
                }
            }
            Modal::RenameTab { input, .. } => input.insert_str(single_line(text).trim()),
            Modal::Palette { filter, selected, .. } => {
                let cleaned = single_line(text);
                let cleaned = cleaned.trim();
                if !cleaned.is_empty() {
                    filter.insert_str(cleaned);
                    *selected = 0;
                }
            }
            Modal::Branches { filter, selected, .. } => {
                let cleaned = single_line(text);
                let cleaned = cleaned.trim();
                if !cleaned.is_empty() {
                    filter.insert_str(cleaned);
                    *selected = 0;
                }
            }
            Modal::QuickOpen { project, filter, results, selected, .. } => {
                let cleaned = text.replace(['\r', '\n'], " ");
                let cleaned = cleaned.trim();
                if !cleaned.is_empty() {
                    filter.insert_str(cleaned);
                    let proj = project.clone();
                    let query = filter.text.clone();
                    let ranked = self.projects.iter().find(|p| p.path == proj)
                        .and_then(|p| p.project_files.as_deref())
                        .map(|f| fuzzy::rank(&query, f, fuzzy::MAX_RESULTS))
                        .unwrap_or_default();
                    *results = ranked;
                    *selected = 0;
                }
            }
            Modal::ProjectSearch {
                engine,
                input,
                matches,
                truncated,
                timed_out,
                error,
                selected,
                searching,
                pending_at,
                search_id,
                cancel,
                ..
            } => {
                if engine.is_some() {
                    let cleaned = text.replace(['\r', '\n'], "");
                    if !cleaned.is_empty() {
                        input.insert_str(&cleaned);
                        if let Some(prev) = cancel.take() {
                            prev.store(true, Ordering::Relaxed);
                        }
                        *search_id += 1;
                        *error = None;
                        if input.text.chars().count() >= PROJECT_SEARCH_MIN_CHARS {
                            *pending_at = Some(Instant::now() + PROJECT_SEARCH_DEBOUNCE);
                            *searching = true;
                        } else {
                            *pending_at = None;
                            *searching = false;
                            matches.clear();
                            *truncated = false;
                            *timed_out = false;
                            *selected = 0;
                        }
                    }
                }
            }
            Modal::Search { pane, input, not_found } => {
                let cleaned = text.replace(['\r', '\n'], "");
                if !cleaned.is_empty() {
                    input.insert_str(&cleaned);
                    let id = *pane;
                    let query = input.text.clone();
                    let found = self.panes.get_mut(&id).is_some_and(|p| p.search_incremental(&query));
                    *not_found = !found;
                }
            }
            Modal::None => {
                if self.focus == Focus::Main {
                    if let Some(pane) = self.active_pane().and_then(|id| self.panes.get(&id)) {
                        pane.paste(text);
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let is_palette = ctrl && matches!(key.code, KeyCode::Char(' ') | KeyCode::Char('@'));
        if !matches!(self.modal, Modal::None) {
            self.handle_modal_key(key);
            return;
        }
        if is_palette {
            self.open_palette(PaletteKind::Commands);
            return;
        }
        if let Some(action) = shortcut_action(&key) {
            if !self.shortcut_belongs_to_program(&key) {
                self.run_action(action);
                return;
            }
        }
        if self.focus == Focus::Sidebar {
            self.handle_sidebar_key(key);
            return;
        }
        if self.focus == Focus::Viewer {
            self.handle_viewer_key(key);
            return;
        }
        let Some(project) = self.project() else {
            if key.code == KeyCode::Char('o') {
                self.open_add_project();
            }
            return;
        };
        match project.tabs.get(project.active_tab) {
            Some(Tab::Term { active, .. }) => {
                let id = *active;
                if let Some(pane) = self.panes.get(&id) {
                    let mode = pane.mode();
                    if let Some(scroll) = terminal_scroll_key(&key, mode) {
                        pane.scroll_to(scroll);
                        return;
                    }
                    if key.code == KeyCode::Enter && key.modifiers == KeyModifiers::SHIFT && !mode.contains(TermMode::DISAMBIGUATE_ESC_CODES) {
                        pane.send_input(keys::shift_enter_bytes(pane.foreground_process().is_some()).to_vec());
                    } else if let Some(bytes) = keys::encode(key, mode, self.enhanced_keys) {
                        pane.send_input(bytes);
                    }
                }
            }
            Some(Tab::Doc { .. }) => self.handle_doc_key(key),
            Some(Tab::Agent { .. }) => self.handle_agent_tab_key(key),
            None => {
                if matches!(key.code, KeyCode::Enter | KeyCode::Char('t')) {
                    self.new_tab(None);
                }
            }
        }
    }

    pub fn open_palette(&mut self, kind: PaletteKind) {
        self.set_modal(Modal::Palette { filter: TextInput::default(), selected: 0, kind });
        self.dirty = true;
    }

    /// Entrées de la palette de commandes (la même liste que dans la version GTK).
    pub fn palette_entries(&self, kind: PaletteKind) -> Vec<Entry> {
        fn e(label: impl Into<String>, keys: impl Into<String>, action: Action) -> Entry {
            Entry { label: label.into(), keys: keys.into(), action }
        }
        let mut v = Vec::new();
        if kind == PaletteKind::Themes {
            let current = self.theme.as_ref().map(|t| t.id.clone());
            let mark = |id: Option<&str>| if current.as_deref() == id { "✓" } else { "" };
            v.push(e(i18n::tr("Système (couleurs du terminal hôte)"), mark(None), Action::SetTheme(None)));
            for t in themes::all() {
                let m = mark(Some(&t.id));
                v.push(e(t.name.clone(), m, Action::SetTheme(Some(t.id.clone()))));
            }
            return v;
        }
        if kind == PaletteKind::AgentHistory {
            let now = util::now_secs();
            if let Some(p) = self.project() {
                for agent in agents::history_agents(&p.agents) {
                    let sym = ui::agent_state_symbol(agent.state);
                    let meta = if agent.tool.is_empty() {
                        agents::format_duration(agent.duration_secs(now))
                    } else {
                        format!("{} · {}", agent.tool, agents::format_duration(agent.duration_secs(now)))
                    };
                    v.push(e(format!("{sym} {}", agent.name), meta, Action::OpenAgent(agent.key.clone())));
                }
            }
            return v;
        }
        v.push(e(i18n::tr("Terminal : nouvel onglet"), i18n::tr("Alt+Maj+T"), Action::NewTab));
        v.push(e(i18n::tr("Terminal : diviser à droite"), i18n::tr("Alt+Maj+D"), Action::SplitRight));
        v.push(e(i18n::tr("Terminal : diviser en bas"), i18n::tr("Alt+Maj+E"), Action::SplitDown));
        v.push(e(i18n::tr("Terminal : fermer le panneau"), i18n::tr("Alt+Maj+W"), Action::ClosePane));
        v.push(e(i18n::tr("Terminal : fermer l'onglet"), "", Action::CloseTab));
        v.push(e(i18n::tr("Terminal : plein écran du panneau"), i18n::tr("Alt+Maj+Z"), Action::Zoom));
        v.push(e(i18n::tr("Terminal : égaliser les panneaux"), "", Action::Equalize));
        v.push(e(i18n::tr("Terminal : onglet suivant"), i18n::tr("Alt+Maj+N"), Action::NextTab));
        v.push(e(i18n::tr("Terminal : onglet précédent"), i18n::tr("Alt+Maj+P"), Action::PrevTab));
        v.push(e(i18n::tr("Terminal : rechercher dans l'historique"), i18n::tr("Alt+Maj+S"), Action::SearchTerminal));
        v.push(e(i18n::tr("Terminal : renommer l'onglet…"), "", Action::RenameTab));
        v.push(e(i18n::tr("Terminal : déplacer l'onglet à gauche"), "", Action::MoveTabLeft));
        v.push(e(i18n::tr("Terminal : déplacer l'onglet à droite"), "", Action::MoveTabRight));
        v.push(e(i18n::tr("Terminal : déplacer le panneau (flèches)"), "", Action::MovePaneMode));
        v.push(e(i18n::tr("Terminal : redimensionner le panneau (flèches)"), "", Action::ResizePaneMode));
        v.push(e(i18n::tr("Terminal : étiqueter les liens, chemins et commits"), i18n::tr("Alt+Maj+U"), Action::Hints));
        v.push(e(i18n::tr("Projet : ajouter un dossier…"), i18n::tr("Alt+Maj+O"), Action::AddProject));
        v.push(e(i18n::tr("Projet : suivant"), i18n::tr("Alt+Maj+PgSuiv"), Action::NextProject));
        v.push(e(i18n::tr("Projet : précédent"), i18n::tr("Alt+Maj+PgPréc"), Action::PrevProject));
        v.push(e(i18n::tr("Projet : nouveau worktree…"), "", Action::NewWorktree));
        v.push(e(i18n::tr("Projet : ouvrir un worktree…"), "", Action::OpenWorktree));
        if self.project().is_some_and(|p| p.worktree_of.is_some()) {
            v.push(e(i18n::tr("Projet : supprimer le worktree…"), "", Action::RemoveWorktree));
        }
        for (i, p) in self.projects.iter().enumerate() {
            v.push(e(i18n::trf("Projet : ouvrir « {name} »", &[("name", &p.name)]), "", Action::OpenProject(i)));
        }
        if self.settings.agents {
            let now = util::now_secs();
            if let Some(p) = self.project() {
                let visible = p.visible_agents(now);
                for agent in &visible {
                    v.push(e(
                        i18n::trf("Agents : {name}", &[("name", &agent.name)]),
                        "",
                        Action::OpenAgent(agent.key.clone()),
                    ));
                }
                for agent in &visible {
                    if agents::stop_target(agent).is_ok() {
                        v.push(e(
                            i18n::trf("Agents : arrêter « {name} »", &[("name", &agent.name)]),
                            "",
                            Action::StopAgent(agent.key.clone()),
                        ));
                    }
                }
            }
            v.push(e(i18n::tr("Agents : historique du projet"), i18n::tr("Alt+Maj+A"), Action::AgentHistory));
            v.push(e(i18n::tr("Agents : instructions pour les IA"), "", Action::AgentInstructions));
        }
        v.push(e(i18n::tr("Git : aller au panneau git"), i18n::tr("Alt+Maj+G"), Action::GitPanel));
        v.push(e(i18n::tr("Git : vue des modifications"), "", Action::GitChanges));
        v.push(e(i18n::tr("Fichiers : arborescence du projet"), i18n::tr("Alt+Maj+F"), Action::FilesTree));
        v.push(e(i18n::tr("Fichiers : documents Markdown"), "", Action::FilesMarkdown));
        v.push(e(i18n::tr("Fichiers : ouvrir un fichier…"), i18n::tr("Alt+Maj+L"), Action::QuickOpen));
        v.push(e(i18n::tr("Fichiers : rechercher dans le projet…"), i18n::tr("Alt+Maj+M"), Action::SearchProject));
        if self.project().is_some_and(|p| p.viewer.is_some()) {
            v.push(e(i18n::tr("Aperçu : fermer"), "", Action::CloseViewer));
            v.push(e(i18n::tr("Éditeur : ouvrir le fichier affiché"), "", Action::EditorOpenViewed));
        }
        v.push(e(i18n::tr("Éditeur : ouvrir le projet"), "", Action::EditorOpenProject));
        if !editor::helix_available() {
            v.push(e(i18n::tr("Éditeur : installer Helix…"), "", Action::InstallHelix));
        }
        for (i, cmd) in self.settings.commands.iter().enumerate() {
            v.push(e(
                i18n::trf("Commande : {name}", &[("name", &cmd.name)]),
                "",
                Action::RunCommand(i),
            ));
        }
        v.push(e(i18n::tr("Git : écrire le message de commit"), i18n::tr("Alt+Maj+C"), Action::CommitMessage));
        v.push(e(i18n::tr("Git : commit"), "", Action::Commit));
        v.push(e(i18n::tr("Git : commit et push"), "", Action::CommitPush));
        v.push(e(i18n::tr("Git : modifier le dernier commit (amend)"), "", Action::Amend));
        if self.ai_available {
            v.push(e(i18n::tr("Git : rédiger le message avec Claude"), "", Action::Generate));
        }
        v.push(e(i18n::tr("Git : synchroniser (pull puis push)"), "", Action::Sync));
        v.push(e(i18n::tr("Git : pull"), "", Action::Pull));
        v.push(e(i18n::tr("Git : push"), "", Action::Push));
        v.push(e(i18n::tr("Git : fetch"), "", Action::Fetch));
        v.push(e(i18n::tr("Git : branches…"), "", Action::Branches));
        v.push(e(i18n::tr("Git : tout indexer"), "", Action::StageAll));
        v.push(e(i18n::tr("Git : tout retirer de l'index"), "", Action::UnstageAll));
        v.push(e(i18n::tr("Git : remiser les modifications (stash)"), "", Action::Stash));
        v.push(e(i18n::tr("Git : appliquer la dernière remise (stash pop)"), "", Action::StashPop));
        v.push(e(i18n::tr("Git : actualiser"), i18n::tr("Alt+Maj+R"), Action::Refresh));
        v.push(e(
            if self.all_branches {
                i18n::tr("Git : graphe, branche courante seulement")
            } else {
                i18n::tr("Git : graphe, toutes les branches")
            },
            "",
            Action::ToggleAllBranches,
        ));
        v.push(e(i18n::tr("Affichage : barre latérale"), i18n::tr("Alt+Maj+B"), Action::ToggleSidebar));
        v.push(e(
            i18n::trf("Affichage : replier ou déplier la carte {name}", &[("name", i18n::tr("Projets"))]),
            "",
            Action::ToggleCard(Card::Projects),
        ));
        v.push(e(
            i18n::trf("Affichage : replier ou déplier la carte {name}", &[("name", i18n::tr("Agents"))]),
            "",
            Action::ToggleCard(Card::Agents),
        ));
        v.push(e(
            i18n::trf("Affichage : replier ou déplier la carte {name}", &[("name", "Git")]),
            "",
            Action::ToggleCard(Card::Git),
        ));
        v.push(e(
            i18n::trf("Affichage : replier ou déplier la carte {name}", &[("name", i18n::tr("Graphe"))]),
            "",
            Action::ToggleCard(Card::Graph),
        ));
        v.push(e(i18n::tr("Affichage : élargir la barre latérale"), "", Action::SidebarWider));
        v.push(e(i18n::tr("Affichage : rétrécir la barre latérale"), "", Action::SidebarNarrower));
        v.push(e(i18n::tr("Affichage : agrandir le panneau Projets"), i18n::tr("Alt+Maj+J"), Action::ProjectsHeight(2)));
        v.push(e(i18n::tr("Affichage : réduire le panneau Projets"), i18n::tr("Alt+Maj+K"), Action::ProjectsHeight(-2)));
        v.push(e(i18n::tr("Affichage : hauteur automatique du panneau Projets"), "", Action::ProjectsHeight(0)));
        v.push(e(i18n::tr("Affichage : agrandir le graphe"), "", Action::GraphBigger));
        v.push(e(i18n::tr("Affichage : réduire le graphe"), "", Action::GraphSmaller));
        v.push(e(i18n::tr("Affichage : thème…"), "", Action::ThemeMenu));
        v.push(e(i18n::tr("Réglages : assistant de configuration…"), "", Action::SetupAssistant));
        if self.settings.nested_launch.remembered().is_some() {
            v.push(e(i18n::tr("Réglages : sidetty dans sidetty, redemander à chaque fois"), "", Action::NestedAskAgain));
        }
        v.push(e(i18n::tr("Aide : raccourcis clavier"), i18n::tr("Alt+Maj+H"), Action::Help));
        if let Some(release) = &self.update.release {
            let version = [("version", release.version.as_str())];
            v.push(e(i18n::trf("Mise à jour : installer sidetty {version}", &version), "", Action::UpdateInstall));
            v.push(e(i18n::trf("Mise à jour : nouveautés de sidetty {version}", &version), "", Action::UpdateNotes));
            v.push(e(i18n::trf("Mise à jour : ignorer la version {version}", &version), "", Action::UpdateSkip));
        }
        v.push(e(i18n::tr("Quitter sidetty"), i18n::tr("Alt+Maj+Q"), Action::Quit));
        v
    }

    pub fn run_action(&mut self, action: Action) {
        self.dirty = true;
        match action {
            Action::NewTab => self.new_tab(None),
            Action::EditorOpenViewed => self.open_viewer_in_editor(),
            Action::DiffNext => self.diff_jump(true),
            Action::DiffPrev => self.diff_jump(false),
            Action::DiffToggleSplit => self.toggle_diff_split(),
            Action::InstallHelix => self.open_helix_install(false),
            Action::EditorOpenProject => {
                if let Some(path) = self.project().map(|p| p.path.to_string_lossy().into_owned()) {
                    self.open_in_editor(editor::Target { file: path, line: None, col: None });
                }
            }
            Action::RunCommand(index) => {
                if let Some(cmd) = self.settings.commands.get(index).cloned() {
                    self.spawn_program(cmd.placement, Some(cmd.name), &cmd.run);
                }
            }
            Action::SplitRight => self.split(Dir::Horizontal),
            Action::SplitDown => self.split(Dir::Vertical),
            Action::ClosePane => self.close_current(),
            Action::Zoom => self.toggle_zoom(),
            Action::Equalize => {
                let mut changed = false;
                if let Some(project) = self.project_mut() {
                    if let Some(Tab::Term { root, .. }) = project.tabs.get_mut(project.active_tab) {
                        root.equalize();
                        changed = true;
                    }
                }
                if changed {
                    self.save_state();
                }
            }
            Action::CloseTab => {
                if let Some(index) = self.project().map(|p| p.active_tab) {
                    self.close_tab(index, true);
                }
            }
            Action::NextTab => self.cycle_tab(1),
            Action::PrevTab => self.cycle_tab(-1),
            Action::Focus(dx, dy) => self.focus_direction(dx, dy),
            Action::AddProject => self.open_add_project(),
            Action::NextProject => self.cycle_project(1),
            Action::PrevProject => self.cycle_project(-1),
            Action::NewWorktree => self.open_new_worktree(None, None),
            Action::OpenWorktree => self.open_worktree_picker(),
            Action::RemoveWorktree => self.ask_remove_worktree(),
            Action::OpenProject(i) => {
                self.set_sidebar_collapsed(false);
                self.activate(i);
                self.focus = Focus::Main;
            }
            Action::AgentsFocus => {
                if !self.settings.agents {
                    return;
                }
                if self.agents_panel_visible() {
                    self.set_sidebar_collapsed(false);
                    self.expand_card(Card::Agents);
                    self.focus = Focus::Sidebar;
                    self.section = Section::Agents;
                } else {
                    self.open_palette(PaletteKind::AgentHistory);
                }
            }
            Action::OpenAgent(key) => {
                if let Some(agent) = self.project().and_then(|p| p.agents.iter().find(|a| a.key == key).cloned()) {
                    self.open_agent(agent);
                }
            }
            Action::StopAgent(key) => {
                if let Some(agent) = self.project().and_then(|p| p.agents.iter().find(|a| a.key == key).cloned()) {
                    self.request_stop_agent(agent);
                }
            }
            Action::AgentHistory => {
                if self.settings.agents {
                    self.open_palette(PaletteKind::AgentHistory);
                }
            }
            Action::AgentInstructions => {
                let targets = agents::existing_instruction_files(&util::home_dir());
                self.set_modal(Modal::Instructions { targets, selected: 0 });
            }
            Action::GitPanel => {
                self.set_sidebar_collapsed(false);
                self.expand_card(Card::Git);
                self.focus = Focus::Sidebar;
                self.section = Section::Changes;
            }
            Action::GitChanges => {
                self.set_sidebar_collapsed(false);
                self.expand_card(Card::Git);
                self.focus = Focus::Sidebar;
                self.section = Section::Changes;
                self.set_git_tab(GitTab::Changes);
            }
            Action::FilesTree => {
                self.set_sidebar_collapsed(false);
                self.expand_card(Card::Git);
                self.focus = Focus::Sidebar;
                self.section = Section::Changes;
                self.set_git_tab(GitTab::Files);
            }
            Action::FilesMarkdown => {
                self.set_sidebar_collapsed(false);
                self.expand_card(Card::Git);
                self.focus = Focus::Sidebar;
                self.section = Section::Changes;
                self.set_git_tab(GitTab::Markdown);
            }
            Action::QuickOpen => self.open_quick_open(),
            Action::SearchProject => self.open_project_search(),
            Action::CloseViewer => self.close_viewer(),
            Action::CommitMessage => self.open_message(false),
            Action::Commit | Action::CommitPush => {
                let draft = self.project().map(|p| p.draft.clone()).unwrap_or_default();
                if draft.trim().is_empty() {
                    self.open_message(false);
                } else {
                    self.commit(draft, false, matches!(action, Action::CommitPush));
                }
            }
            Action::Amend => self.open_message(true),
            Action::Generate => self.generate_message(),
            Action::Sync => self.network(i18n::n_("Synchronisation"), "sync"),
            Action::Pull => self.network(i18n::n_("Pull"), "pull"),
            Action::Push => self.network(i18n::n_("Push"), "push"),
            Action::Fetch => self.network(i18n::n_("Fetch"), "fetch"),
            Action::Branches => self.open_branches(),
            Action::StageAll => self.git_op(i18n::tr("Indexation"), None, false, |r| r.stage_all().map(|_| String::new())),
            Action::UnstageAll => self.git_op(i18n::tr("Retrait de l'index"), None, false, |r| r.unstage_all().map(|_| String::new())),
            Action::Stash => self.git_op(i18n::tr("Remise"), Some(i18n::tr("Modifications remisées (stash)").into()), false, |r| r.stash()),
            Action::StashPop => self.git_op(i18n::tr("Application de la remise"), Some(i18n::tr("Remise appliquée").into()), false, |r| r.stash_pop()),
            Action::Refresh => {
                if let Some(i) = self.active {
                    self.projects[i].project_files = None;
                    self.request_refresh(i, Duration::ZERO, false);
                    self.reload_graph(true);
                    match self.git_tab {
                        GitTab::Files => self.refresh_files_tree(),
                        GitTab::Markdown => self.refresh_markdown_list(),
                        GitTab::Changes => {}
                    }
                }
            }
            Action::ToggleAllBranches => {
                self.all_branches = !self.all_branches;
                self.toast(if self.all_branches { i18n::tr("Graphe : toutes les branches") } else { i18n::tr("Graphe : branche courante") });
                self.save_state();
                self.reload_graph(true);
            }
            Action::ToggleSidebar => {
                self.set_sidebar_collapsed(!self.sidebar_collapsed);
            }
            Action::ToggleCard(card) => {
                self.set_sidebar_collapsed(false);
                self.toggle_card(card);
            }
            Action::ProjectsHeight(delta) => {
                self.set_sidebar_collapsed(false);
                self.expand_card(Card::Projects);
                if delta == 0 {
                    self.projects_height = None;
                } else {
                    let current = if self.hit.projects_area.height >= 3 {
                        self.hit.projects_area.height
                    } else {
                        self.projects_height.unwrap_or_else(|| crate::ui::auto_projects_height(self.project_rows().len()))
                    };
                    self.resize_projects(current.saturating_add_signed(delta));
                }
                self.save_state();
            }
            Action::SidebarWider => {
                self.set_sidebar_collapsed(false);
                self.sidebar_width = (self.sidebar_width + 4).min(120);
                self.save_state();
            }
            Action::SidebarNarrower => {
                self.set_sidebar_collapsed(false);
                self.sidebar_width = self.sidebar_width.saturating_sub(4).max(24);
                self.save_state();
            }
            Action::GraphBigger | Action::GraphSmaller => {
                self.set_sidebar_collapsed(false);
                self.expand_card(Card::Git);
                self.expand_card(Card::Graph);
                let current = self.hit.graph_area.height.max(3);
                let next = if matches!(action, Action::GraphBigger) { current + 3 } else { current.saturating_sub(3).max(3) };
                self.graph_height = Some(next);
                self.save_state();
            }
            Action::ThemeMenu => self.open_palette(PaletteKind::Themes),
            Action::SetTheme(id) => {
                self.theme = id.as_deref().and_then(themes::find);
                let name = self.theme.as_ref().map(|t| t.name.clone()).unwrap_or_else(|| i18n::tr("Système").into());
                self.toast(i18n::trf("Thème : {name}", &[("name", &name)]));
                self.save_state();
            }
            Action::SetupAssistant => self.open_setup(false),
            Action::Help => self.set_modal(Modal::Help { scroll: 0 }),
            Action::OpenPalette => self.open_palette(PaletteKind::Commands),
            Action::WindowMinimize => self.request_window(WindowRequest::Minimize),
            Action::WindowMaximize => self.request_window(WindowRequest::ToggleMaximize),
            Action::UpdateInstall => self.update_button(UpdateButton::Install),
            Action::UpdateNotes => self.update_button(UpdateButton::Notes),
            Action::UpdateSkip => self.update_button(UpdateButton::Skip),
            Action::NestedAskAgain => self.nested_ask_again(),
            Action::Quit => self.request_quit(),
            Action::SearchTerminal => self.open_search(),
            Action::RenameTab => self.open_rename_active_tab(),
            Action::MoveTabLeft => self.move_tab(-1),
            Action::MoveTabRight => self.move_tab(1),
            Action::MovePaneMode => self.open_pane_mode(PaneModeKind::Move),
            Action::ResizePaneMode => self.open_pane_mode(PaneModeKind::Resize),
            Action::Hints => self.open_hints(),
        }
    }

    fn open_search(&mut self) {
        let Some(id) = self.active_pane() else { return };
        self.focus = Focus::Main;
        if matches!(self.modal, Modal::Search { pane, .. } if pane == id) {
            return;
        }
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.clear_search();
        }
        self.set_modal(Modal::Search { pane: id, input: TextInput::default(), not_found: false });
        self.dirty = true;
    }

    fn close_search(&mut self) {
        if let Modal::Search { pane, .. } = std::mem::replace(&mut self.modal, Modal::None) {
            if let Some(p) = self.panes.get_mut(&pane) {
                p.clear_search();
            }
            self.focus = Focus::Main;
            self.dirty = true;
        }
    }

    fn cycle_project(&mut self, step: isize) {
        let n = self.projects.len() as isize;
        if n == 0 {
            return;
        }
        let current = self.active.unwrap_or(0) as isize;
        self.activate(((current + step).rem_euclid(n)) as usize);
    }

    fn open_add_project(&mut self) {
        let start = self
            .project()
            .and_then(|p| p.path.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(util::home_dir);
        let mut text = util::shorten_home(&start);
        if !text.ends_with('/') {
            text.push('/');
        }
        self.set_modal(Modal::AddProject { input: TextInput::new(&text) });
    }

    fn open_or_activate_worktree(&mut self, wt_path: &Path) {
        let canon = wt_path.canonicalize().unwrap_or_else(|_| wt_path.to_path_buf());
        if let Some(i) = self.project_index(&canon) {
            self.set_sidebar_collapsed(false);
            self.activate(i);
            self.focus = Focus::Main;
            return;
        }
        if !canon.is_dir() {
            self.toast(i18n::tr("Ce dossier n'existe pas"));
            return;
        }
        let main_repo = self.project().and_then(|p| {
            p.worktree_of
                .clone()
                .or_else(|| p.repo.as_ref().map(|r| r.root.canonicalize().unwrap_or_else(|_| r.root.clone())))
        });
        let main_for_wt = main_repo.filter(|m| m != &canon);
        self.set_sidebar_collapsed(false);
        self.add_worktree_project(&canon, main_for_wt.as_deref(), None, true);
        self.focus = Focus::Main;
    }

    fn open_new_worktree(&mut self, initial_branch: Option<&str>, initial_branches: Option<Vec<Branch>>) {
        let Some(project) = self.project() else { return };
        let Some(repo) = project.repo.clone() else {
            if project.discovered {
                self.toast(i18n::tr("Ce dossier n'est pas un dépôt git"));
            } else {
                self.toast(i18n::tr("Lecture du dépôt…"));
            }
            return;
        };
        let path = project.path.clone();
        let main_repo = project
            .worktree_of
            .clone()
            .unwrap_or_else(|| repo.root.canonicalize().unwrap_or_else(|_| repo.root.clone()));
        let branch_text = initial_branch.unwrap_or("").trim();
        let branches = initial_branches.clone().unwrap_or_default();
        let folder_text = default_worktree_folder_text(&main_repo, branch_text, &branches);
        let loading = initial_branches.is_none();
        self.set_modal(Modal::NewWorktree {
            branch: TextInput::new(branch_text),
            folder: TextInput::new(&folder_text),
            folder_edited: false,
            focus: WorktreeField::Branch,
            main_repo,
            branches,
            selected: 0,
            loading,
        });
        if loading {
            let tx = self.tx.clone();
            thread::spawn(move || {
                let result = repo.branches();
                let _ = tx.send(AppEvent::Git(GitMsg::Branches { project: path, result }));
            });
        }
        self.dirty = true;
    }

    fn submit_new_worktree(&mut self, branch: String, folder_text: String, main_repo: PathBuf, branches: Vec<Branch>) {
        let Some(project) = self.project() else { return };
        let Some(repo) = project.repo.clone() else { return };
        let branch = branch.trim().to_string();
        let folder = util::expand_path(folder_text.trim());
        if branch.is_empty() || folder.as_os_str().is_empty() {
            return;
        }
        let mode = compute_worktree_mode(&branch, &branches);
        let id = project.id;
        let lock = project.write_lock.clone();
        let tx = self.tx.clone();
        self.busy += 1;
        self.dirty = true;
        thread::spawn(move || {
            let result = {
                let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                worktree::add_worktree(&repo.root, &branch, &folder, mode)
            };
            let _ = tx.send(AppEvent::Git(GitMsg::WorktreeAdded { project: id, main_repo, folder, result }));
        });
    }

    fn open_worktree_picker(&mut self) {
        let Some(project) = self.project() else { return };
        let Some(repo) = project.repo.clone() else {
            if project.discovered {
                self.toast(i18n::tr("Ce dossier n'est pas un dépôt git"));
            } else {
                self.toast(i18n::tr("Lecture du dépôt…"));
            }
            return;
        };
        let main_repo = project
            .worktree_of
            .clone()
            .unwrap_or_else(|| repo.root.canonicalize().unwrap_or_else(|_| repo.root.clone()));
        let path = project.path.clone();
        let tx = self.tx.clone();
        self.set_modal(Modal::OpenWorktree { list: Vec::new(), selected: 0, loading: true, main_repo: main_repo.clone() });
        thread::spawn(move || {
            let result = worktree::list_worktrees(&repo.root);
            let _ = tx.send(AppEvent::Git(GitMsg::Worktrees { project: path, main_repo, result }));
        });
        self.dirty = true;
    }

    fn ask_remove_worktree(&mut self) {
        let Some(project) = self.project() else { return };
        let Some(main_repo) = project.worktree_of.clone() else { return };
        let path = project.path.clone();
        let name = project.name.clone();
        let branch = project.status.as_ref().and_then(|s| s.branch.as_deref()).map(git::display_ref).unwrap_or_else(|| "HEAD".into());
        self.set_modal(Modal::Confirm {
            title: i18n::trf("Supprimer le worktree {name} ?", &[("name", &name)]),
            body: i18n::trf(
                "Le dossier {path} sera effacé. La branche {branch} est conservée.",
                &[("path", &util::shorten_home(&path)), ("branch", &branch)],
            ),
            action: Pending::RemoveWorktree { path, main_repo, check_running: true },
        });
        self.dirty = true;
    }

    fn handle_doc_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('e') {
            let change = self.project().and_then(|p| {
                let Some(Tab::Doc { key, .. }) = p.tabs.get(p.active_tab) else { return None };
                let st = p.status.as_ref()?;
                st.conflicts.iter().chain(&st.staged).chain(&st.unstaged).chain(&st.untracked)
                    .find(|c| format!("diff:{:?}:{}", c.group, c.path) == *key).cloned()
            });
            if let Some(change) = change {
                self.open_change_in_editor(change);
            }
            return;
        }
        match key.code {
            KeyCode::Char('n' | '}') => return self.diff_jump(true),
            KeyCode::Char('p' | '{') => return self.diff_jump(false),
            KeyCode::Char('v') => return self.toggle_diff_split(),
            _ => {}
        }
        let height = self.hit.doc_area.map(|r| r.height as usize).unwrap_or(20);
        let Some(project) = self.project_mut() else { return };
        let Some(Tab::Doc { lines, scroll, .. }) = project.tabs.get_mut(project.active_tab) else { return };
        let max = lines.len().saturating_sub(height);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => *scroll = (*scroll + 1).min(max),
            KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(' ') => *scroll = (*scroll + height.saturating_sub(2)).min(max),
            KeyCode::PageUp => *scroll = scroll.saturating_sub(height.saturating_sub(2)),
            KeyCode::Home | KeyCode::Char('g') => *scroll = 0,
            KeyCode::End | KeyCode::Char('G') => *scroll = max,
            KeyCode::Esc | KeyCode::Char('q') => self.close_doc_tab(),
            _ => {}
        }
    }

    /// Fait défiler le diff affiché jusqu'au bloc modifié suivant (ou précédent).
    fn diff_jump(&mut self, forward: bool) {
        let height = self.hit.doc_area.map(|r| r.height as usize).unwrap_or(20);
        let Some(project) = self.project_mut() else { return };
        let Some(Tab::Doc { lines, scroll, diff: Some(doc), .. }) = project.tabs.get_mut(project.active_tab) else { return };
        let max = lines.len().saturating_sub(height);
        let target = if forward { diff_view::next_start(&doc.starts, *scroll) } else { diff_view::prev_start(&doc.starts, *scroll) };
        let moved = match target.map(|t| t.min(max)).filter(|t| *t != *scroll) {
            Some(t) => {
                *scroll = t;
                true
            }
            None => false,
        };
        if !moved {
            self.toast(if forward { i18n::tr("Pas d'autre bloc modifié plus bas") } else { i18n::tr("Pas d'autre bloc modifié plus haut") });
        }
        self.dirty = true;
    }

    /// Diffs côte à côte, ou en une colonne.
    fn toggle_diff_split(&mut self) {
        self.diff_split = !self.diff_split;
        self.dirty = true;
    }

    fn handle_agent_tab_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('x') {
            let agent = self.project().and_then(|p| match p.tabs.get(p.active_tab) {
                Some(Tab::Agent { agent, .. }) => Some(agent.clone()),
                _ => None,
            });
            if let Some(agent) = agent {
                self.request_stop_agent(agent);
            }
            return;
        }
        let height = self.hit.agent_log_area.map(|r| r.height as usize).unwrap_or(20);
        let Some(project) = self.project_mut() else { return };
        let Some(Tab::Agent { agent, entries, cache, prompts_expanded, compact, scroll, follow, .. }) =
            project.tabs.get_mut(project.active_tab)
        else {
            return;
        };
        let max = cache.lines.len().saturating_sub(height);
        if *follow {
            *scroll = max;
        }
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                *scroll = (*scroll + 1).min(max);
                *follow = *scroll >= max;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                *scroll = scroll.saturating_sub(1);
                *follow = false;
            }
            KeyCode::PageDown | KeyCode::Char(' ') => {
                *scroll = (*scroll + height.saturating_sub(2)).min(max);
                *follow = *scroll >= max;
            }
            KeyCode::PageUp => {
                *scroll = scroll.saturating_sub(height.saturating_sub(2));
                *follow = false;
            }
            KeyCode::Home | KeyCode::Char('g') => {
                *scroll = 0;
                *follow = false;
            }
            KeyCode::End | KeyCode::Char('G') => {
                *scroll = max;
                *follow = true;
            }
            KeyCode::Char('e') => {
                *prompts_expanded = !*prompts_expanded;
                if cache.width > 0 {
                    let w = cache.width;
                    cache.sync(entries, agent.state, w, *prompts_expanded, *compact, scroll, *follow, height);
                }
            }
            KeyCode::Char('c') => {
                *compact = !*compact;
                if cache.width > 0 {
                    let w = cache.width;
                    cache.sync(entries, agent.state, w, *prompts_expanded, *compact, scroll, *follow, height);
                }
            }
            KeyCode::Char('n') => {
                if let Some(target) = ui::jump_landmark(&cache.landmark_offsets, *scroll, true) {
                    *scroll = target.min(max);
                    *follow = *scroll >= max;
                }
            }
            KeyCode::Char('N') => {
                if let Some(target) = ui::jump_landmark(&cache.landmark_offsets, *scroll, false) {
                    *scroll = target.min(max);
                    *follow = false;
                }
            }
            KeyCode::Esc | KeyCode::Char('q') => self.close_doc_tab(),
            _ => {}
        }
    }

    fn handle_sidebar_key(&mut self, key: KeyEvent) {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Esc => {
                self.focus = Focus::Main;
                return;
            }
            KeyCode::Tab => {
                if let Some(next) = next_section(self.section, self.agents_panel_visible(), &self.collapsed_cards, true) {
                    self.section = next;
                } else {
                    self.focus = Focus::Main;
                }
                return;
            }
            KeyCode::BackTab => {
                if let Some(prev) = next_section(self.section, self.agents_panel_visible(), &self.collapsed_cards, false) {
                    self.section = prev;
                } else {
                    self.focus = Focus::Main;
                }
                return;
            }
            KeyCode::Char('-') => {
                self.toggle_card(Card::from_section(self.section));
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => return self.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => return self.move_selection(1),
            KeyCode::PageUp => return self.move_selection(-10),
            KeyCode::PageDown => return self.move_selection(10),
            KeyCode::Home => return self.move_selection(-100_000),
            KeyCode::End => return self.move_selection(100_000),
            _ => {}
        }
        // Actions communes à toute la barre latérale.
        match key.code {
            KeyCode::Char('c') => return self.open_message(false),
            KeyCode::Char('m') => return self.open_message(true),
            KeyCode::Char('p') if !shift => return self.network(i18n::n_("Push"), "push"),
            KeyCode::Char('P') => return self.network(i18n::n_("Pull"), "pull"),
            KeyCode::Char('f') => return self.network(i18n::n_("Fetch"), "fetch"),
            KeyCode::Char('y') => return self.network(i18n::n_("Synchronisation"), "sync"),
            KeyCode::Char('b') => return self.open_branches(),
            KeyCode::Char('z') => {
                return self.git_op(i18n::tr("Remise"), Some(i18n::tr("Modifications remisées (stash)").into()), false, |r| r.stash());
            }
            KeyCode::Char('Z') => {
                return self.git_op(i18n::tr("Application de la remise"), Some(i18n::tr("Remise appliquée").into()), false, |r| r.stash_pop());
            }
            KeyCode::Char('g') => return self.generate_message(),
            KeyCode::Char('o') | KeyCode::Char('+') => return self.open_add_project(),
            KeyCode::Char('r') => {
                if let Some(i) = self.active {
                    self.request_refresh(i, Duration::ZERO, false);
                    self.reload_graph(true);
                    match self.git_tab {
                        GitTab::Files => self.refresh_files_tree(),
                        GitTab::Markdown => self.refresh_markdown_list(),
                        GitTab::Changes => {}
                    }
                }
                return;
            }
            KeyCode::Char('i') => {
                if self.project().is_some_and(|p| p.discovered && p.repo.is_none()) {
                    self.init_repo();
                }
                return;
            }
            KeyCode::Char('O') => {
                if let Some(op) = self.project().and_then(|p| p.status.as_ref()).and_then(|s| s.operation.clone()) {
                    self.set_modal(Modal::Confirm {
                        title: i18n::trf("Abandonner le {op} ?", &[("op", &op)]),
                        body: i18n::tr("Le dépôt reviendra à son état d'avant l'opération.").into(),
                        action: Pending::AbortOperation(op),
                    });
                }
                return;
            }
            KeyCode::Char('C') => {
                if let Some(op) = self.project().and_then(|p| p.status.as_ref()).and_then(|s| s.operation.clone()) {
                    if op != "merge" {
                        self.git_op(&i18n::trf("Poursuite du {op}", &[("op", &op)]), None, false, move |r| r.continue_operation(&op));
                    }
                }
                return;
            }
            _ => {}
        }
        match self.section {
            Section::Projects => match (self.selected_project_row(), key.code) {
                // Ligne « worktrees (n) » : Entrée, espace ou ←/→ déplient ou replient.
                (Some(ProjectRow::Worktrees { main, expanded, .. }), code) => {
                    let wanted = match code {
                        KeyCode::Enter | KeyCode::Char(' ') => Some(!expanded),
                        KeyCode::Right => Some(true),
                        KeyCode::Left => Some(false),
                        _ => None,
                    };
                    if wanted.is_some_and(|w| w != expanded) {
                        self.toggle_worktree_group(&main);
                    }
                }
                // Ligne « branches (n) » : comme « worktrees (n) ».
                (Some(ProjectRow::Branches { main, expanded, .. }), code) => {
                    let wanted = match code {
                        KeyCode::Enter | KeyCode::Char(' ') => Some(!expanded),
                        KeyCode::Right => Some(true),
                        KeyCode::Left => Some(false),
                        _ => None,
                    };
                    if wanted.is_some_and(|w| w != expanded) {
                        self.toggle_branch_group(&main);
                    }
                }
                // Une branche : Entrée l'ouvre (jamais une bascule), Espace ou F10 ouvre son menu,
                // ← replie les branches du dépôt.
                (Some(ProjectRow::Branch { main, name }), KeyCode::Enter) => self.run_branch_action(&main, &name, None),
                (Some(ProjectRow::Branch { main, name }), KeyCode::Char(' ') | KeyCode::F(10)) => {
                    let (x, y) = self
                        .hit
                        .branches
                        .iter()
                        .find(|(m, n, _)| *m == main && *n == name)
                        .map(|(_, _, r)| (r.x + 4, r.y + 1))
                        .unwrap_or((2, 2));
                    self.open_branch_menu(main, name, x, y);
                }
                (Some(ProjectRow::Branch { main, .. }), KeyCode::Left) => self.toggle_branch_group(&main),
                (Some(ProjectRow::Project(i)), KeyCode::Enter) => {
                    self.activate(i);
                    self.focus = Focus::Main;
                }
                (Some(ProjectRow::Project(i)), KeyCode::Delete | KeyCode::Char('x') | KeyCode::Char('d')) => {
                    self.ask_remove_project(i);
                }
                // Menu du projet (comme le clic droit) ; `m` est déjà pris par le message de commit.
                (Some(ProjectRow::Project(i)), KeyCode::Char(' ') | KeyCode::F(10)) => {
                    let (x, y) = self.hit.projects.iter().find(|(j, _)| *j == i).map(|(_, r)| (r.x + 2, r.y + 1)).unwrap_or((2, 2));
                    self.open_project_menu(i, x, y);
                }
                _ => {}
            },
            Section::Agents => {
                if key.code == KeyCode::Enter {
                    let now = util::now_secs();
                    let chosen = self.project().and_then(|p| p.visible_agents(now).get(self.sel_agent).cloned().cloned());
                    if let Some(agent) = chosen {
                        self.open_agent(agent);
                    }
                }
            }
            Section::Changes => {
                match key.code {
                    KeyCode::Char('t') => return self.cycle_git_tab(1),
                    KeyCode::Char('T') => return self.cycle_git_tab(-1),
                    _ => {}
                }
                match self.git_tab {
                    GitTab::Changes => {
                        let selected = self.selected_change();
                        match key.code {
                            KeyCode::Enter => {
                                if let Some(change) = selected {
                                    self.open_change(change);
                                }
                            }
                            KeyCode::Char('e') => {
                                if let Some(change) = selected {
                                    self.open_change_in_editor(change);
                                }
                            }
                            KeyCode::Char(' ') | KeyCode::Char('s') => {
                                if let Some(change) = selected {
                                    self.stage_toggle(change);
                                }
                            }
                            KeyCode::Char('u') => {
                                if let Some(change) = selected.filter(|c| c.group == Group::Staged) {
                                    self.stage_toggle(change);
                                }
                            }
                            KeyCode::Char('x') | KeyCode::Char('d') => {
                                if let Some(change) = selected {
                                    self.ask_discard(vec![change]);
                                }
                            }
                            KeyCode::Char('X') | KeyCode::Char('D') => {
                                if let Some(st) = self.project().and_then(|p| p.status.as_ref()) {
                                    self.ask_discard(st.unstaged.iter().chain(&st.untracked).cloned().collect());
                                }
                            }
                            KeyCode::Char('a') => self.git_op(i18n::tr("Indexation"), None, false, |r| r.stage_all().map(|_| String::new())),
                            KeyCode::Char('A') => self.git_op(i18n::tr("Retrait de l'index"), None, false, |r| r.unstage_all().map(|_| String::new())),
                            _ => {}
                        }
                    }
                    GitTab::Files => match key.code {
                        KeyCode::Enter => self.activate_file_row(self.sel_file),
                        KeyCode::Char('e') => self.open_file_row_in_editor(self.sel_file),
                        KeyCode::Right | KeyCode::Char('l') => self.expand_selected_dir(),
                        KeyCode::Left | KeyCode::Char('h') => self.collapse_or_parent_dir(),
                        _ => {}
                    },
                    GitTab::Markdown => match key.code {
                        KeyCode::Enter => self.activate_md_row(self.sel_md),
                        KeyCode::Char('e') => {
                            if let Some(file) = self.md_file_at(self.sel_md) {
                                self.open_in_editor(editor::Target { file: file.to_string_lossy().into_owned(), line: None, col: None });
                            }
                        }
                        KeyCode::Right | KeyCode::Char('l') => self.md_expand_or_collapse(true),
                        KeyCode::Left | KeyCode::Char('h') => self.md_expand_or_collapse(false),
                        _ => {}
                    },
                }
            }
            Section::Graph => match key.code {
                KeyCode::Enter => {
                    if let Some(commit) = self.project().and_then(|p| p.graph.get(self.sel_commit)).map(|r| r.commit.clone()) {
                        self.open_commit(commit);
                    }
                }
                KeyCode::Char('v') | KeyCode::Char('a') => {
                    self.all_branches = !self.all_branches;
                    self.toast(if self.all_branches { i18n::tr("Graphe : toutes les branches") } else { i18n::tr("Graphe : branche courante") });
                    self.save_state();
                    self.reload_graph(true);
                }
                _ => {}
            },
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let clamp = |value: usize, len: usize| -> usize {
            if len == 0 { 0 } else { (value as isize + delta).clamp(0, len as isize - 1) as usize }
        };
        match self.section {
            Section::Projects => self.sel_project = clamp(self.sel_project, self.project_rows().len()),
            Section::Agents => {
                let now = util::now_secs();
                let n = self.project().map(|p| p.visible_agents(now).len()).unwrap_or(0);
                self.sel_agent = clamp(self.sel_agent, n);
            }
            Section::Changes => match self.git_tab {
                GitTab::Changes => {
                    let n = self.project().map(|p| p.change_count()).unwrap_or(0);
                    self.sel_change = clamp(self.sel_change, n);
                }
                GitTab::Files => {
                    let rows = self.project().map(|p| p.tree_rows()).unwrap_or_default();
                    self.sel_file = clamp(self.sel_file, rows.len());
                    self.sel_file_path = rows.get(self.sel_file).and_then(|r| r.key_path()).map(String::from);
                }
                GitTab::Markdown => {
                    let keys: Vec<String> = self.project().map(|p| p.md_rows().iter().map(|r| r.key(&p.md_files)).collect()).unwrap_or_default();
                    self.sel_md = clamp(self.sel_md, keys.len());
                    self.sel_md_path = keys.get(self.sel_md).cloned();
                }
            },
            Section::Graph => {
                let n = self.project().map(|p| p.graph.len()).unwrap_or(0);
                self.sel_commit = clamp(self.sel_commit, n);
                self.maybe_load_more_graph();
            }
        }
        self.dirty = true;
    }

    fn maybe_load_more_graph(&mut self) {
        let Some(index) = self.active else { return };
        let p = &mut self.projects[index];
        if p.graph_has_more && self.sel_commit + 20 >= p.graph.len() {
            p.graph_has_more = false;
            p.graph_limit += GRAPH_PAGE;
            self.reload_graph(true);
        }
    }

    fn handle_modal_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let modal = std::mem::replace(&mut self.modal, Modal::None);
        match modal {
            Modal::None => {}
            Modal::HelixDownload => {
                let failed = self.helix_dl.as_ref().is_some_and(|d| d.error.is_some());
                self.modal = Modal::HelixDownload;
                match (key.code, failed) {
                    (KeyCode::Esc, false) => self.helix_button(HelixButton::Hide),
                    (KeyCode::Char('a' | 'A' | 'c' | 'C'), false) => self.helix_button(HelixButton::Cancel),
                    (KeyCode::Enter | KeyCode::Char('r' | 'R'), true) => self.helix_button(HelixButton::Retry),
                    (KeyCode::Esc | KeyCode::Char('q'), true) => self.helix_button(HelixButton::Close),
                    _ => {}
                }
            }
            Modal::SwitchGuard { branch, kind, title, body, mut selected } => match key.code {
                KeyCode::Esc | KeyCode::Char('n' | 'N' | 'q') => {}
                KeyCode::Enter => self.confirm_switch(branch, kind, selected),
                KeyCode::Char('w' | 'W') => self.confirm_switch(branch, kind, SwitchChoice::Worktree),
                KeyCode::Char('b' | 'B' | 's' | 'S') => self.confirm_switch(branch, kind, SwitchChoice::Switch),
                KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('h' | 'l') => {
                    let order = [SwitchChoice::Worktree, SwitchChoice::Switch, SwitchChoice::Cancel];
                    let at = order.iter().position(|c| *c == selected).unwrap_or(0);
                    let back = matches!(key.code, KeyCode::Left | KeyCode::BackTab | KeyCode::Char('h'));
                    selected = order[if back { (at + order.len() - 1) % order.len() } else { (at + 1) % order.len() }];
                    self.modal = Modal::SwitchGuard { branch, kind, title, body, selected };
                }
                _ => self.modal = Modal::SwitchGuard { branch, kind, title, body, selected },
            },
            Modal::NestedLaunch { dirs, stream, mut remember, mut selected } => match key.code {
                KeyCode::Esc => nested::reply(stream, nested::Choice::Cancel),
                KeyCode::Enter => self.confirm_nested(stream, remember, selected),
                KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('h' | 'l') => {
                    selected = if selected == nested::Choice::Here { nested::Choice::Window } else { nested::Choice::Here };
                    self.modal = Modal::NestedLaunch { dirs, stream, remember, selected };
                }
                KeyCode::Char(' ') => {
                    remember = !remember;
                    self.modal = Modal::NestedLaunch { dirs, stream, remember, selected };
                }
                _ => self.modal = Modal::NestedLaunch { dirs, stream, remember, selected },
            },
            Modal::Palette { mut filter, mut selected, kind } => {
                let entries = filter_entries(self.palette_entries(kind), &filter.text);
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Char(' ') | KeyCode::Char('@') if ctrl => {
                        // Ctrl+Espace deux fois : envoie Ctrl+Espace au programme.
                        if let Some(pane) = self.active_pane().and_then(|id| self.panes.get(&id)) {
                            pane.send_input(vec![0]);
                        }
                        return;
                    }
                    KeyCode::Enter => {
                        if let Some(entry) = entries.into_iter().nth(selected) {
                            self.run_action(entry.action);
                        }
                        return;
                    }
                    KeyCode::Down => selected = (selected + 1).min(entries.len().saturating_sub(1)),
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::PageDown => selected = (selected + 10).min(entries.len().saturating_sub(1)),
                    KeyCode::PageUp => selected = selected.saturating_sub(10),
                    _ => {
                        if filter.edit(&key) {
                            selected = 0;
                        }
                    }
                }
                self.modal = Modal::Palette { filter, selected, kind };
            }
            Modal::Help { mut scroll } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter | KeyCode::Char('?') => {}
                KeyCode::Down | KeyCode::Char('j') => {
                    scroll = scroll.saturating_add(1);
                    self.modal = Modal::Help { scroll };
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    scroll = scroll.saturating_sub(1);
                    self.modal = Modal::Help { scroll };
                }
                KeyCode::PageDown | KeyCode::Char(' ') => {
                    scroll = scroll.saturating_add(10);
                    self.modal = Modal::Help { scroll };
                }
                KeyCode::PageUp => {
                    scroll = scroll.saturating_sub(10);
                    self.modal = Modal::Help { scroll };
                }
                KeyCode::Home | KeyCode::Char('g') => {
                    self.modal = Modal::Help { scroll: 0 };
                }
                _ => self.modal = Modal::Help { scroll },
            },
            Modal::Instructions { targets, mut selected } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {}
                KeyCode::Char('c') | KeyCode::Char('C') => {
                    util::copy_to_clipboard(agents::INSTRUCTIONS_TEXT, &mut self.clipboard);
                    self.toast(i18n::tr("Instructions copiées"));
                    self.modal = Modal::Instructions { targets, selected };
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    selected = (selected + 1).min(targets.len().saturating_sub(1));
                    self.modal = Modal::Instructions { targets, selected };
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    selected = selected.saturating_sub(1);
                    self.modal = Modal::Instructions { targets, selected };
                }
                KeyCode::Enter | KeyCode::Char('a') | KeyCode::Char('A') => {
                    if let Some(target) = targets.get(selected) {
                        let shown = util::shorten_home(&target.path);
                        self.modal = Modal::Confirm {
                            title: i18n::tr("Ajouter les instructions ?").into(),
                            body: i18n::trf("Ajouter ou mettre à jour le bloc sidetty dans « {path} ».", &[("path", &shown)]),
                            action: Pending::WriteInstructions(target.path.clone()),
                        };
                    } else {
                        self.modal = Modal::Instructions { targets, selected };
                    }
                }
                _ => self.modal = Modal::Instructions { targets, selected },
            },
            Modal::Error { title, body, scroll } => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => {}
                KeyCode::Down | KeyCode::Char('j') => self.modal = Modal::Error { title, body, scroll: scroll.saturating_add(1) },
                KeyCode::Up | KeyCode::Char('k') => self.modal = Modal::Error { title, body, scroll: scroll.saturating_sub(1) },
                KeyCode::PageDown | KeyCode::Char(' ') => self.modal = Modal::Error { title, body, scroll: scroll.saturating_add(10) },
                KeyCode::PageUp => self.modal = Modal::Error { title, body, scroll: scroll.saturating_sub(10) },
                KeyCode::Home | KeyCode::Char('g') => self.modal = Modal::Error { title, body, scroll: 0 },
                _ => self.modal = Modal::Error { title, body, scroll },
            },
            Modal::Confirm { title, body, action } => match key.code {
                KeyCode::Enter | KeyCode::Char('o') | KeyCode::Char('O') | KeyCode::Char('y') | KeyCode::Char('Y') => self.run_pending(action),
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {}
                _ => self.modal = Modal::Confirm { title, body, action },
            },
            Modal::Message { mut input, amend } => {
                match key.code {
                    KeyCode::Esc => {
                        if let Some(p) = self.project_mut() {
                            p.draft = input.text.clone();
                        }
                        return;
                    }
                    KeyCode::Enter if alt => input.insert('\n'),
                    KeyCode::Enter => {
                        if let Some(p) = self.project_mut() {
                            p.draft = input.text.clone();
                        }
                        self.commit(input.text.clone(), amend, false);
                        return;
                    }
                    KeyCode::Char('p') if ctrl => {
                        if let Some(p) = self.project_mut() {
                            p.draft = input.text.clone();
                        }
                        self.commit(input.text.clone(), amend, true);
                        return;
                    }
                    KeyCode::Char('g') if ctrl => {
                        if let Some(p) = self.project_mut() {
                            p.draft = input.text.clone();
                        }
                        self.generate_message();
                    }
                    KeyCode::Up => {
                        input.home();
                        input.left();
                        input.home();
                    }
                    KeyCode::Down => {
                        input.end();
                        input.right();
                    }
                    _ => {
                        input.edit(&key);
                    }
                }
                if matches!(self.modal, Modal::None) {
                    self.modal = Modal::Message { input, amend };
                }
            }
            Modal::AddProject { mut input } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Enter => {
                    let path = util::expand_path(&input.text);
                    if path.is_dir() {
                        self.add_project(&path, true);
                        self.toast(i18n::trf("Projet ajouté : {path}", &[("path", &util::shorten_home(&path))]));
                    } else {
                        self.toast(i18n::tr("Ce dossier n'existe pas"));
                        self.modal = Modal::AddProject { input };
                    }
                }
                KeyCode::Tab => {
                    if let Some(completed) = util::complete_dir(&input.text) {
                        input = TextInput::new(&completed);
                    }
                    self.modal = Modal::AddProject { input };
                }
                _ => {
                    input.edit(&key);
                    self.modal = Modal::AddProject { input };
                }
            },
            Modal::NewWorktree {
                mut branch,
                mut folder,
                mut folder_edited,
                mut focus,
                main_repo,
                branches,
                mut selected,
                loading,
            } => {
                let suggestions = filter_branches(&branches, &branch.text);
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::BackTab => {
                        focus = match focus {
                            WorktreeField::Branch => WorktreeField::Folder,
                            WorktreeField::Folder => WorktreeField::Branch,
                        };
                    }
                    KeyCode::Tab => match focus {
                        WorktreeField::Branch => {
                            if let Some(cand) = suggestions.get(selected) {
                                if branch.text != cand.name {
                                    branch = TextInput::new(&cand.name);
                                    selected = 0;
                                    if !folder_edited {
                                        let f = default_worktree_folder_text(&main_repo, &branch.text, &branches);
                                        folder = TextInput::new(&f);
                                    }
                                } else {
                                    focus = WorktreeField::Folder;
                                }
                            } else {
                                focus = WorktreeField::Folder;
                            }
                        }
                        WorktreeField::Folder => {
                            focus = WorktreeField::Branch;
                        }
                    },
                    KeyCode::Down if focus == WorktreeField::Branch => {
                        selected = (selected + 1).min(suggestions.len().saturating_sub(1));
                    }
                    KeyCode::Up if focus == WorktreeField::Branch => {
                        selected = selected.saturating_sub(1);
                    }
                    KeyCode::Enter => {
                        if branch.text.trim().is_empty() {
                            if let Some(cand) = suggestions.get(selected) {
                                branch = TextInput::new(&cand.name);
                                selected = 0;
                                if !folder_edited {
                                    let f = default_worktree_folder_text(&main_repo, &branch.text, &branches);
                                    folder = TextInput::new(&f);
                                }
                                focus = WorktreeField::Folder;
                            }
                        } else if !folder.text.trim().is_empty() {
                            self.submit_new_worktree(branch.text, folder.text, main_repo, branches);
                            return;
                        } else {
                            focus = WorktreeField::Folder;
                        }
                    }
                    _ => match focus {
                        WorktreeField::Branch => {
                            let prev = branch.text.clone();
                            if branch.edit(&key) && branch.text != prev {
                                selected = 0;
                                if !folder_edited {
                                    let f = default_worktree_folder_text(&main_repo, &branch.text, &branches);
                                    folder = TextInput::new(&f);
                                }
                            }
                        }
                        WorktreeField::Folder => {
                            let prev = folder.text.clone();
                            if folder.edit(&key) && folder.text != prev {
                                folder_edited = true;
                            }
                        }
                    },
                }
                self.modal = Modal::NewWorktree { branch, folder, folder_edited, focus, main_repo, branches, selected, loading };
            }
            Modal::OpenWorktree { list, mut selected, loading, main_repo } => match key.code {
                KeyCode::Esc => return,
                KeyCode::Down => {
                    selected = (selected + 1).min(list.len().saturating_sub(1));
                    self.modal = Modal::OpenWorktree { list, selected, loading, main_repo };
                }
                KeyCode::Up => {
                    selected = selected.saturating_sub(1);
                    self.modal = Modal::OpenWorktree { list, selected, loading, main_repo };
                }
                KeyCode::Enter => {
                    if let Some(wt) = list.get(selected) {
                        if wt.prunable || !wt.path.is_dir() {
                            self.toast(i18n::tr("Ce dossier n'existe pas"));
                            self.modal = Modal::OpenWorktree { list, selected, loading, main_repo };
                            return;
                        }
                        let path = wt.path.clone();
                        self.add_worktree_project(&path, Some(&main_repo), None, true);
                        self.focus = Focus::Main;
                    }
                }
                _ => {
                    self.modal = Modal::OpenWorktree { list, selected, loading, main_repo };
                }
            },
            Modal::Branches { mut filter, list, mut selected, loading } => {
                let visible: Vec<&Branch> = filter_branches(&list, &filter.text);
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Down => selected = (selected + 1).min(visible.len().saturating_sub(1)),
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::Enter => {
                        let name = filter.text.trim().to_string();
                        if let Some(branch) = visible.get(selected) {
                            if !branch.current {
                                if let Some(wt_path) = branch.worktree_path.clone() {
                                    self.open_or_activate_worktree(&wt_path);
                                } else {
                                    let b = (*branch).clone();
                                    self.switch_branch(b);
                                }
                            }
                        } else if !name.is_empty() {
                            self.create_branch(name);
                        }
                        return;
                    }
                    KeyCode::Char('w') if ctrl => {
                        let initial = visible
                            .get(selected)
                            .map(|b| b.name.clone())
                            .or_else(|| {
                                let t = filter.text.trim();
                                (!t.is_empty()).then(|| t.to_string())
                            });
                        self.open_new_worktree(initial.as_deref(), Some(list));
                        return;
                    }
                    KeyCode::Char('n') if ctrl => {
                        let name = filter.text.trim().to_string();
                        if !name.is_empty() {
                            self.create_branch(name);
                            return;
                        }
                    }
                    KeyCode::Char('f') if ctrl => {
                        if let Some(branch) = visible.get(selected).filter(|b| !b.current) {
                            // Noms masqués (caractères de contrôle et bidi) : la fenêtre montre le nom vu dans la liste.
                            let current = self
                                .project()
                                .and_then(|p| p.status.as_ref())
                                .and_then(|s| s.branch.as_deref())
                                .map(git::display_ref)
                                .unwrap_or_else(|| "HEAD".into());
                            let shown = git::display_ref(&branch.name);
                            self.modal = Modal::Confirm {
                                title: i18n::tr("Fusionner la branche ?").into(),
                                body: i18n::trf("Fusionner « {branch} » dans « {current} ».", &[("branch", &shown), ("current", &current)]),
                                action: Pending::Merge { name: branch.name.clone(), remote: branch.remote },
                            };
                            return;
                        }
                    }
                    KeyCode::Char('d') if ctrl => {
                        if let Some(branch) = visible.get(selected).filter(|b| !b.current && !b.remote) {
                            let shown = git::display_ref(&branch.name);
                            let body = if branch.merged {
                                i18n::trf("La branche locale « {name} » sera supprimée.", &[("name", &shown)])
                            } else {
                                i18n::trf(
                                    "La branche locale « {name} » sera supprimée (git refusera si elle n'est pas fusionnée).",
                                    &[("name", &shown)],
                                )
                            };
                            self.modal = Modal::Confirm {
                                title: i18n::tr("Supprimer la branche ?").into(),
                                body,
                                action: Pending::DeleteBranch(branch.name.clone()),
                            };
                            return;
                        }
                    }
                    _ => {
                        if filter.edit(&key) {
                            selected = 0;
                        }
                    }
                }
                self.modal = Modal::Branches { filter, list, selected, loading };
            }
            Modal::ContextMenu { pane, x, y, link, items, mut selected } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Up => {
                    selected = context_menu_step(&items, selected, -1);
                    self.modal = Modal::ContextMenu { pane, x, y, link, items, selected };
                }
                KeyCode::Down => {
                    selected = context_menu_step(&items, selected, 1);
                    self.modal = Modal::ContextMenu { pane, x, y, link, items, selected };
                }
                KeyCode::Enter => {
                    if let Some(ContextEntry::Item { action, enabled: true, .. }) = items.get(selected) {
                        self.run_context_action(pane, link, *action);
                    }
                }
                _ => {
                    self.modal = Modal::ContextMenu { pane, x, y, link, items, selected };
                }
            },
            Modal::Setup(mut setup) => {
                if matches!(shortcut_action(&key), Some(Action::Quit)) {
                    let cancel = setup.cancel();
                    i18n::init(cancel.restore_lang);
                    self.theme = cancel.restore_theme_id.as_deref().and_then(themes::find);
                    self.request_quit();
                    return;
                }
                match key.code {
                    KeyCode::Esc => {
                        self.cancel_setup(*setup);
                        return;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        setup.move_up();
                        self.sync_setup_preview(&setup);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        setup.move_down();
                        self.sync_setup_preview(&setup);
                    }
                    KeyCode::Char(' ') => {
                        setup.toggle_current();
                    }
                    KeyCode::Left | KeyCode::Backspace => {
                        setup.back();
                    }
                    KeyCode::Enter => {
                        if let Some(outcome) = setup.next() {
                            self.apply_setup_outcome(outcome);
                            return;
                        }
                    }
                    _ => {}
                }
                self.modal = Modal::Setup(setup);
            }
            Modal::Search { pane, mut input, mut not_found } => {
                if matches!(shortcut_action(&key), Some(Action::SearchTerminal)) {
                    self.modal = Modal::Search { pane, input, not_found };
                    return;
                }
                match key.code {
                    KeyCode::Esc => {
                        if let Some(p) = self.panes.get_mut(&pane) {
                            p.clear_search();
                        }
                        self.focus = Focus::Main;
                        return;
                    }
                    KeyCode::Enter | KeyCode::Up => {
                        if !input.text.is_empty() {
                            let found = self.panes.get_mut(&pane).is_some_and(|p| p.search_step(&input.text, true));
                            not_found = !found;
                        }
                    }
                    KeyCode::Down => {
                        if !input.text.is_empty() {
                            let found = self.panes.get_mut(&pane).is_some_and(|p| p.search_step(&input.text, false));
                            not_found = !found;
                        }
                    }
                    KeyCode::PageUp => {
                        if let Some(p) = self.panes.get(&pane) {
                            p.scroll_to(Scroll::PageUp);
                        }
                    }
                    KeyCode::PageDown => {
                        if let Some(p) = self.panes.get(&pane) {
                            p.scroll_to(Scroll::PageDown);
                        }
                    }
                    _ => {
                        let prev = input.text.clone();
                        if input.edit(&key) && input.text != prev {
                            if input.text.is_empty() {
                                if let Some(p) = self.panes.get_mut(&pane) {
                                    p.clear_search();
                                }
                                not_found = false;
                            } else {
                                let found = self.panes.get_mut(&pane).is_some_and(|p| p.search_incremental(&input.text));
                                not_found = !found;
                            }
                        }
                    }
                }
                self.modal = Modal::Search { pane, input, not_found };
            }
            Modal::RenameTab { index, mut input } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Enter => self.rename_tab(index, &input.text),
                _ => {
                    input.edit(&key);
                    self.modal = Modal::RenameTab { index, input };
                }
            },
            Modal::PaneMode { kind, mut changed } => match key.code {
                KeyCode::Enter | KeyCode::Esc => {
                    self.exit_pane_mode(kind, changed);
                }
                KeyCode::Left => {
                    match kind {
                        PaneModeKind::Move => self.move_active_pane(-1, 0),
                        PaneModeKind::Resize => changed |= self.resize_active_pane(Dir::Horizontal, false),
                    }
                    self.modal = Modal::PaneMode { kind, changed };
                }
                KeyCode::Right => {
                    match kind {
                        PaneModeKind::Move => self.move_active_pane(1, 0),
                        PaneModeKind::Resize => changed |= self.resize_active_pane(Dir::Horizontal, true),
                    }
                    self.modal = Modal::PaneMode { kind, changed };
                }
                KeyCode::Up => {
                    match kind {
                        PaneModeKind::Move => self.move_active_pane(0, -1),
                        PaneModeKind::Resize => changed |= self.resize_active_pane(Dir::Vertical, false),
                    }
                    self.modal = Modal::PaneMode { kind, changed };
                }
                KeyCode::Down => {
                    match kind {
                        PaneModeKind::Move => self.move_active_pane(0, 1),
                        PaneModeKind::Resize => changed |= self.resize_active_pane(Dir::Vertical, true),
                    }
                    self.modal = Modal::PaneMode { kind, changed };
                }
                _ => {
                    self.modal = Modal::PaneMode { kind, changed };
                }
            },
            Modal::Hints { pane, hints, mut typed } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Modifier(_) => {
                    self.modal = Modal::Hints { pane, hints, typed };
                }
                KeyCode::Backspace => {
                    typed.pop();
                    self.modal = Modal::Hints { pane, hints, typed };
                }
                KeyCode::Char(c) if c.is_ascii_alphabetic() && !ctrl && !alt => {
                    let ch = if key.modifiers.contains(KeyModifiers::SHIFT) || c.is_ascii_uppercase() {
                        c.to_ascii_uppercase()
                    } else {
                        c.to_ascii_lowercase()
                    };
                    typed.push(ch);
                    let prefix = typed.to_ascii_lowercase();
                    if let Some(hit) = hints.iter().find(|h| h.label == prefix) {
                        let link = hit.link.clone();
                        if typed.chars().any(|t| t.is_ascii_uppercase()) {
                            let text = link.copy_text();
                            util::copy_to_clipboard(&text, &mut self.clipboard);
                            self.toast(i18n::trf("Copié : {text}", &[("text", &text)]));
                        } else {
                            self.open_link(Some(pane), link);
                        }
                    } else if hints.iter().any(|h| h.label.starts_with(&prefix)) {
                        self.modal = Modal::Hints { pane, hints, typed };
                    }
                }
                _ => {}
            },
            Modal::QuickOpen { project, mut filter, mut results, mut selected, loading } => {
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Enter => {
                        let chosen = results.get(selected).copied().and_then(|file_idx| {
                            self.project_index(&project)
                                .and_then(|pi| self.projects[pi].project_files.as_ref())
                                .and_then(|files| files.get(file_idx).cloned())
                        });
                        if let Some(rel_path) = chosen {
                            let (_, line) = fuzzy::parse_query(&filter.text);
                            self.open_project_file(rel_path, line, None, alt);
                            return;
                        }
                    }
                    KeyCode::Down => selected = (selected + 1).min(results.len().saturating_sub(1)),
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::PageDown => selected = (selected + 10).min(results.len().saturating_sub(1)),
                    KeyCode::PageUp => selected = selected.saturating_sub(10),
                    _ => {
                        if !alt && filter.edit(&key) {
                            results = self.rank_project_files(&project, &filter.text);
                            selected = 0;
                        }
                    }
                }
                self.modal = Modal::QuickOpen { project, filter, results, selected, loading };
            }
            Modal::ProjectSearch {
                project,
                engine,
                mut input,
                mut regex,
                mut matches,
                matched_query,
                matched_regex,
                mut truncated,
                mut timed_out,
                mut error,
                mut selected,
                mut searching,
                mut pending_at,
                mut search_id,
                mut cancel,
            } => {
                let mut query_changed = false;
                match key.code {
                    KeyCode::Esc => {
                        if let Some(prev) = cancel.take() {
                            prev.store(true, Ordering::Relaxed);
                        }
                        return;
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') if ctrl => {
                        if engine.is_some() {
                            regex = !regex;
                            query_changed = true;
                        }
                    }
                    KeyCode::Enter => {
                        if pending_at.is_some() && engine.is_some() && input.text.chars().count() >= PROJECT_SEARCH_MIN_CHARS {
                            pending_at = None;
                            if let Some(prev) = cancel.take() {
                                prev.store(true, Ordering::Relaxed);
                            }
                            search_id += 1;
                            searching = true;
                            error = None;
                            let eng = engine.unwrap();
                            cancel = Some(self.spawn_project_search(project.clone(), eng, input.text.clone(), regex, search_id));
                        } else if let Some(m) = matches.get(selected).cloned() {
                            if let Some(prev) = cancel.take() {
                                prev.store(true, Ordering::Relaxed);
                            }
                            self.open_project_file(m.path, Some(m.line), Some(m.col), alt);
                            return;
                        }
                    }
                    KeyCode::Down => selected = (selected + 1).min(matches.len().saturating_sub(1)),
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::PageDown => selected = (selected + 10).min(matches.len().saturating_sub(1)),
                    KeyCode::PageUp => selected = selected.saturating_sub(10),
                    _ => {
                        if engine.is_some() && !alt {
                            let prev_text = input.text.clone();
                            if input.edit(&key) && input.text != prev_text {
                                query_changed = true;
                            }
                        }
                    }
                }
                if query_changed {
                    if let Some(prev) = cancel.take() {
                        prev.store(true, Ordering::Relaxed);
                    }
                    search_id += 1;
                    error = None;
                    if input.text.chars().count() >= PROJECT_SEARCH_MIN_CHARS {
                        pending_at = Some(Instant::now() + PROJECT_SEARCH_DEBOUNCE);
                        searching = true;
                    } else {
                        pending_at = None;
                        searching = false;
                        matches.clear();
                        truncated = false;
                        timed_out = false;
                        selected = 0;
                    }
                }
                self.modal = Modal::ProjectSearch {
                    project,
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
                    pending_at,
                    search_id,
                    cancel,
                };
            }
        }
    }

    /// Branche choisie dans la liste des branches : même protection que la liste des projets.
    fn switch_branch(&mut self, branch: Branch) {
        let kind = if branch.remote { SwitchKind::Remote } else { SwitchKind::Local };
        self.request_switch(branch.name, kind);
    }

    /// `git switch -c` change la branche du dossier : même protection qu'une bascule.
    fn create_branch(&mut self, name: String) {
        self.request_switch(name, SwitchKind::Create);
    }

    fn run_pending(&mut self, action: Pending) {
        match action {
            Pending::Discard(changes) => self.git_op(i18n::tr("Annulation"), None, false, move |r| r.discard(&changes).map(|_| String::new())),
            Pending::RemoveProject(path) => self.remove_project(&path),
            Pending::Quit => self.quit = true,
            Pending::ClosePane(id) => self.close_pane(id, false),
            Pending::CloseTab(index) => self.close_tab(index, false),
            Pending::Merge { name, remote } => {
                let shown = git::display_ref(&name);
                let msg = i18n::trf("« {name} » fusionnée", &[("name", &shown)]);
                let desc = i18n::trf("Fusion de {name}", &[("name", &shown)]);
                self.git_op(&desc, Some(msg), false, move |r| r.merge(&name, remote));
            }
            Pending::DeleteBranch(name) => {
                let shown = git::display_ref(&name);
                let msg = i18n::trf("Branche « {name} » supprimée", &[("name", &shown)]);
                let desc = i18n::trf("Suppression de {name}", &[("name", &shown)]);
                self.git_op(&desc, Some(msg), false, move |r| r.delete_branch(&name));
            }
            Pending::AbortOperation(op) => {
                let desc = i18n::trf("Abandon du {op}", &[("op", &op)]);
                self.git_op(&desc, None, false, move |r| r.abort_operation(&op));
            }
            Pending::WriteInstructions(path) => {
                let shown = util::shorten_home(&path);
                match agents::upsert_instructions(&path) {
                    Ok(agents::UpsertOutcome::Replaced) => {
                        self.toast(i18n::trf("Instructions mises à jour dans {path}", &[("path", &shown)]));
                    }
                    Ok(agents::UpsertOutcome::Appended) => {
                        self.toast(i18n::trf("Instructions ajoutées à {path}", &[("path", &shown)]));
                    }
                    Err(e) => {
                        self.error(i18n::tr("Instructions pour les IA"), &e.to_string());
                    }
                }
            }
            Pending::StopAgent { agent, force } => match agents::stop_agent(&agent, force) {
                Ok(()) => {
                    if force {
                        self.stop_requests.remove(&agent.key);
                        self.toast(i18n::trf("Arrêt forcé : {name}", &[("name", &agent.name)]));
                    } else {
                        self.stop_requests.insert(agent.key.clone(), Instant::now());
                        self.toast(i18n::trf("Arrêt demandé : {name}", &[("name", &agent.name)]));
                    }
                    let now = Instant::now();
                    self.last_agents_poll = now.checked_sub(AGENTS_POLL_ACTIVE).unwrap_or(now);
                }
                Err(err) => {
                    if matches!(err, agents::StopError::AlreadyFinished) {
                        self.stop_requests.remove(&agent.key);
                    }
                    self.toast(err.user_message());
                }
            },
            Pending::RemoveWorktree { path, main_repo, check_running } => {
                if check_running {
                    let running: Vec<String> = self
                        .pane_project
                        .iter()
                        .filter(|(_, pp)| pp.as_path() == path.as_path())
                        .filter_map(|(id, _)| self.panes.get(id).and_then(|pane| pane.foreground_process()))
                        .collect();
                    if !running.is_empty() {
                        let (title, body) = if running.len() == 1 {
                            (
                                i18n::tr("Fermer ce terminal ?").into(),
                                i18n::trf("« {name} » est encore en cours d'exécution.", &[("name", &running[0])]),
                            )
                        } else {
                            let mut uniq = running;
                            uniq.sort();
                            uniq.dedup();
                            (
                                i18n::tr("Fermer cet onglet ?").into(),
                                i18n::trf("Toujours en cours d'exécution : {list}.", &[("list", &uniq.join(", "))]),
                            )
                        };
                        self.modal = Modal::Confirm {
                            title,
                            body,
                            action: Pending::RemoveWorktree { path, main_repo, check_running: false },
                        };
                        return;
                    }
                }
                // Les terminaux restent utilisables si Git refuse la suppression.
                // Seul le succès de cette opération fermera le projet d'origine.
                let Some(i) = self.project_index(&path) else { return };
                let id = self.projects[i].id;
                let name = self.projects[i].name.clone();
                let lock = self.projects[self.project_index(&main_repo).unwrap_or(i)].write_lock.clone();
                let tx = self.tx.clone();
                self.busy += 1;
                self.dirty = true;
                thread::spawn(move || {
                    let result = {
                        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        worktree::remove_worktree(&main_repo, &path)
                    };
                    let _ = tx.send(AppEvent::Git(GitMsg::WorktreeRemoved { project: id, main_repo, name, result }));
                });
            }
        }
    }

    // ------------------------------------------------------------------ //
    // Souris
    // ------------------------------------------------------------------ //

    pub(crate) fn handle_mouse(&mut self, mouse: MouseEvent) {
        let (x, y) = (mouse.column, mouse.row);
        let inside = |r: &Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
        if !matches!(self.modal, Modal::None) {
            if matches!(self.modal, Modal::Hints { .. }) {
                if matches!(mouse.kind, MouseEventKind::Down(_)) {
                    self.modal = Modal::None;
                }
                return;
            }
            if matches!(self.modal, Modal::ContextMenu { .. }) {
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some((idx, _)) = self.hit.context_menu_items.iter().find(|(_, r)| inside(r)).copied() {
                            if let Modal::ContextMenu { pane, x: mx, y: my, link, items, selected } =
                                std::mem::replace(&mut self.modal, Modal::None)
                            {
                                if let Some(ContextEntry::Item { action, enabled: true, .. }) = items.get(idx) {
                                    self.run_context_action(pane, link, *action);
                                } else {
                                    // Entrée grisée : ignorée, le menu reste ouvert.
                                    self.modal = Modal::ContextMenu { pane, x: mx, y: my, link, items, selected };
                                }
                            }
                        } else if !self.hit.context_menu_rect.is_some_and(|r| inside(&r)) {
                            self.modal = Modal::None;
                        }
                    }
                    MouseEventKind::Down(_) => {
                        if !self.hit.context_menu_rect.is_some_and(|r| inside(&r)) {
                            self.modal = Modal::None;
                        }
                    }
                    MouseEventKind::Moved => {
                        if let Some((idx, _)) = self.hit.context_menu_items.iter().find(|(_, r)| inside(r)).copied() {
                            if let Modal::ContextMenu { items, selected, .. } = &mut self.modal {
                                if matches!(items.get(idx), Some(ContextEntry::Item { enabled: true, .. })) && *selected != idx {
                                    *selected = idx;
                                    self.dirty = true;
                                }
                            }
                        }
                    }
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {}
                    _ => {}
                }
                return;
            }
            if let Modal::Search { pane, .. } = self.modal {
                match mouse.kind {
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                        let up = matches!(mouse.kind, MouseEventKind::ScrollUp);
                        if self.pane_rect(pane).is_some_and(|r| inside(&r)) {
                            if let Some(p) = self.panes.get(&pane) {
                                p.scroll(if up { 3 } else { -3 });
                            }
                        }
                    }
                    MouseEventKind::Down(_) => {
                        if !self.hit.search_bar.is_some_and(|r| inside(&r)) {
                            self.close_search();
                        }
                    }
                    _ => {}
                }
                return;
            }
            if let Modal::PaneMode { kind, changed } = self.modal {
                if matches!(mouse.kind, MouseEventKind::Down(_)) {
                    self.modal = Modal::None;
                    self.exit_pane_mode(kind, changed);
                }
                return;
            }
            if matches!(self.modal, Modal::HelixDownload) {
                if let MouseEventKind::Down(MouseButton::Left) = mouse.kind {
                    if let Some(button) = self.hit.helix_buttons.iter().find(|(_, r)| inside(r)).map(|(b, _)| *b) {
                        self.helix_button(button);
                    }
                }
                return;
            }
            if matches!(self.modal, Modal::SwitchGuard { .. }) {
                if let MouseEventKind::Down(MouseButton::Left) = mouse.kind {
                    if let Some(choice) = self.hit.switch_buttons.iter().find(|(_, r)| inside(r)).map(|(c, _)| *c) {
                        if let Modal::SwitchGuard { branch, kind, .. } = std::mem::replace(&mut self.modal, Modal::None) {
                            self.confirm_switch(branch, kind, choice);
                        }
                    }
                }
                return;
            }
            if matches!(self.modal, Modal::NestedLaunch { .. }) {
                if let MouseEventKind::Down(MouseButton::Left) = mouse.kind {
                    let choice = self.hit.nested_buttons.iter().find(|(_, r)| inside(r)).map(|(c, _)| *c);
                    if let Some(choice) = choice {
                        if let Modal::NestedLaunch { stream, remember, .. } = std::mem::replace(&mut self.modal, Modal::None) {
                            self.confirm_nested(stream, remember, choice);
                        }
                    } else if self.hit.nested_remember.is_some_and(|r| inside(&r)) {
                        if let Modal::NestedLaunch { remember, .. } = &mut self.modal {
                            *remember = !*remember;
                            self.dirty = true;
                        }
                    }
                }
                return;
            }
            if matches!(self.modal, Modal::Setup(_)) {
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some(action) = self.hit.setup_actions.iter().find(|(_, r)| inside(r)).map(|(a, _)| *a) {
                            if let Modal::Setup(mut setup) = std::mem::replace(&mut self.modal, Modal::None) {
                                match action {
                                    SetupAction::Skip => self.cancel_setup(*setup),
                                    SetupAction::Back => {
                                        setup.back();
                                        self.modal = Modal::Setup(setup);
                                    }
                                    SetupAction::NextOrStart => {
                                        if let Some(outcome) = setup.next() {
                                            self.apply_setup_outcome(outcome);
                                        } else {
                                            self.modal = Modal::Setup(setup);
                                        }
                                    }
                                }
                            }
                            return;
                        }
                        if let Some(idx) = self.hit.setup_items.iter().find(|(_, r)| inside(r)).map(|(i, _)| *i) {
                            if let Modal::Setup(mut setup) = std::mem::replace(&mut self.modal, Modal::None) {
                                setup.click_item(idx);
                                self.sync_setup_preview(&setup);
                                self.modal = Modal::Setup(setup);
                            }
                        }
                    }
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                        let up = matches!(mouse.kind, MouseEventKind::ScrollUp);
                        if let Modal::Setup(mut setup) = std::mem::replace(&mut self.modal, Modal::None) {
                            if up {
                                setup.move_up();
                            } else {
                                setup.move_down();
                            }
                            self.sync_setup_preview(&setup);
                            self.modal = Modal::Setup(setup);
                        }
                    }
                    _ => {}
                }
                return;
            }
            if let MouseEventKind::Down(MouseButton::Left) = mouse.kind {
                let alt = mouse.modifiers.contains(KeyModifiers::ALT);
                if let Modal::Palette { filter, kind, .. } = &self.modal {
                    let (filter, kind) = (filter.text.clone(), *kind);
                    if let Some((i, _)) = self.hit.palette_items.iter().find(|(_, r)| inside(r)) {
                        let i = *i;
                        self.modal = Modal::None;
                        if let Some(entry) = filter_entries(self.palette_entries(kind), &filter).into_iter().nth(i) {
                            self.run_action(entry.action);
                        }
                        return;
                    }
                    if !self.hit.modal_rect.is_some_and(|r| inside(&r)) {
                        self.modal = Modal::None;
                    }
                    return;
                }
                if let Modal::QuickOpen { project, filter, results, .. } = &self.modal {
                    if let Some((i, _)) = self.hit.palette_items.iter().find(|(_, r)| inside(r)) {
                        let i = *i;
                        let chosen = results.get(i).copied().and_then(|file_idx| {
                            self.project_index(project)
                                .and_then(|pi| self.projects[pi].project_files.as_ref())
                                .and_then(|files| files.get(file_idx).cloned())
                        });
                        let (_, line) = fuzzy::parse_query(&filter.text);
                        self.modal = Modal::None;
                        if let Some(rel_path) = chosen {
                            self.open_project_file(rel_path, line, None, alt);
                        }
                        return;
                    }
                    if !self.hit.modal_rect.is_some_and(|r| inside(&r)) {
                        self.modal = Modal::None;
                    }
                    return;
                }
                if let Modal::ProjectSearch { matches, .. } = &self.modal {
                    if let Some((i, _)) = self.hit.palette_items.iter().find(|(_, r)| inside(r)) {
                        let chosen = matches.get(*i).cloned();
                        if let Modal::ProjectSearch { cancel: Some(c), .. } = std::mem::replace(&mut self.modal, Modal::None) {
                            c.store(true, Ordering::Relaxed);
                        }
                        if let Some(m) = chosen {
                            self.open_project_file(m.path, Some(m.line), Some(m.col), alt);
                        }
                        return;
                    }
                    if !self.hit.modal_rect.is_some_and(|r| inside(&r)) {
                        if let Modal::ProjectSearch { cancel: Some(c), .. } = std::mem::replace(&mut self.modal, Modal::None) {
                            c.store(true, Ordering::Relaxed);
                        }
                    }
                    return;
                }
                if matches!(self.modal, Modal::Help { .. } | Modal::Error { .. }) {
                    self.modal = Modal::None;
                }
            }
            if let MouseEventKind::ScrollDown | MouseEventKind::ScrollUp = mouse.kind {
                let up = matches!(mouse.kind, MouseEventKind::ScrollUp);
                match &self.modal {
                    Modal::Help { .. } => {
                        if let Modal::Help { scroll } = &mut self.modal {
                            *scroll = if up { scroll.saturating_sub(3) } else { scroll.saturating_add(3) };
                        }
                    }
                    Modal::Error { .. } => {
                        if let Modal::Error { scroll, .. } = &mut self.modal {
                            *scroll = if up { scroll.saturating_sub(3) } else { scroll.saturating_add(3) };
                        }
                    }
                    Modal::Instructions { .. } => {
                        if let Modal::Instructions { targets, selected } = &mut self.modal {
                            let max = targets.len().saturating_sub(1);
                            *selected = if up { selected.saturating_sub(1) } else { (*selected + 1).min(max) };
                        }
                    }
                    Modal::Palette { filter, kind, .. } => {
                        let max = filter_entries(self.palette_entries(*kind), &filter.text).len().saturating_sub(1);
                        if let Modal::Palette { selected, .. } = &mut self.modal {
                            *selected = if up { selected.saturating_sub(1) } else { (*selected + 1).min(max) };
                        }
                    }
                    Modal::Branches { filter, list, .. } => {
                        let max = filter_branches(list, &filter.text).len().saturating_sub(1);
                        if let Modal::Branches { selected, .. } = &mut self.modal {
                            *selected = if up { selected.saturating_sub(1) } else { (*selected + 1).min(max) };
                        }
                    }
                    Modal::QuickOpen { .. } => {
                        if let Modal::QuickOpen { results, selected, .. } = &mut self.modal {
                            let max = results.len().saturating_sub(1);
                            *selected = if up { selected.saturating_sub(1) } else { (*selected + 1).min(max) };
                        }
                    }
                    Modal::ProjectSearch { .. } => {
                        if let Modal::ProjectSearch { matches, selected, .. } = &mut self.modal {
                            let max = matches.len().saturating_sub(1);
                            *selected = if up { selected.saturating_sub(1) } else { (*selected + 1).min(max) };
                        }
                    }
                    Modal::OpenWorktree { list, .. } => {
                        let max = list.len().saturating_sub(1);
                        if let Modal::OpenWorktree { selected, .. } = &mut self.modal {
                            *selected = if up { selected.saturating_sub(1) } else { (*selected + 1).min(max) };
                        }
                    }
                    Modal::NewWorktree { branch, branches, .. } => {
                        let max = filter_branches(branches, &branch.text).len().saturating_sub(1);
                        if let Modal::NewWorktree { selected, .. } = &mut self.modal {
                            *selected = if up { selected.saturating_sub(1) } else { (*selected + 1).min(max) };
                        }
                    }
                    _ => {}
                }
            }
            return;
        }
        // Bulle de mise à jour : ses boutons, et aucun clic ne passe au terminal dessous (un
        // glisser commencé ailleurs continue, pour ne pas bloquer une sélection en cours).
        let pointing = matches!(
            mouse.kind,
            MouseEventKind::Down(_) | MouseEventKind::Moved | MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
        );
        if pointing && self.hit.update_rect.is_some_and(|r| inside(&r)) {
            if let MouseEventKind::Down(MouseButton::Left) = mouse.kind {
                if let Some(button) = self.hit.update_buttons.iter().find(|(_, r)| inside(r)).map(|(b, _)| *b) {
                    self.update_button(button);
                }
            }
            return;
        }
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) && !mouse.modifiers.contains(KeyModifiers::SHIFT) {
            self.text_selection = None;
        }
        // Bordure ou onglet en cours de déplacement.
        if let Some(mut drag) = self.drag.clone() {
            match mouse.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    if let Drag::Tab { mut index, mut dragged, last_x } = drag {
                        if let Some((target, _)) = self.hit.tabs.iter().find(|(_, r)| x >= r.x && x < r.right().saturating_add(3)) {
                            let target = *target;
                            let moving_right = target > index && x > last_x;
                            let moving_left = target < index && x < last_x;
                            if moving_right || moving_left {
                                if let Some(project) = self.project_mut() {
                                    if index < project.tabs.len() && target < project.tabs.len() {
                                        let tab = project.tabs.remove(index);
                                        project.tabs.insert(target, tab);
                                        project.active_tab = target;
                                        project.viewer_prev_tab = project
                                            .viewer_prev_tab
                                            .map(|prev| shift_tab_index_on_move(prev, index, target));
                                        index = target;
                                        dragged = true;
                                        self.dirty = true;
                                    }
                                }
                            }
                        }
                        self.drag = Some(Drag::Tab { index, dragged, last_x: x });
                        return;
                    }
                    if let Drag::Graph { start_y, ref mut dragged } = drag {
                        if y != start_y {
                            *dragged = true;
                        }
                        self.drag = Some(drag.clone());
                    }
                    self.drag_to(&drag, x, y);
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    self.drag = None;
                    match drag {
                        Drag::Graph { dragged: false, .. } => self.toggle_card(Card::Graph),
                        Drag::Tab { dragged: false, .. } => {}
                        Drag::Tab { dragged: true, .. } => {
                            self.last_tab_click = None;
                            self.save_state();
                        }
                        _ => self.save_state(),
                    }
                }
                _ => {}
            }
            return;
        }
        if let MouseEventKind::Down(MouseButton::Left) = mouse.kind {
            if self.hit.sidebar_border.is_some_and(|r| inside(&r)) {
                self.drag = Some(Drag::Sidebar);
                return;
            }
            if let Some((action, _)) = self.hit.buttons.iter().find(|(_, r)| inside(r)).cloned() {
                self.run_action(action);
                return;
            }
            if self.hit.collapse_sidebar.is_some_and(|r| inside(&r)) {
                self.set_sidebar_collapsed(true);
                return;
            }
            if self.hit.add_project.is_some_and(|r| inside(&r)) {
                self.open_add_project();
                return;
            }
            if self.hit.projects_border.is_some_and(|r| inside(&r)) {
                self.drag = Some(Drag::Projects);
                return;
            }
            if self.hit.graph_border.is_some_and(|r| inside(&r)) {
                self.drag = Some(Drag::Graph { start_y: y, dragged: false });
                return;
            }
            if self.hit.viewer_border.is_some_and(|r| inside(&r)) {
                self.drag = Some(Drag::Viewer);
                return;
            }
            if let Some(sep) = self.hit.seps.iter().find(|s| inside(&s.rect)).cloned() {
                self.drag = Some(Drag::Separator(sep));
                return;
            }
            if let Some((rail_hit, _)) = self.hit.rail_items.iter().find(|(_, r)| inside(r)).copied() {
                match rail_hit {
                    RailHit::Expand => self.set_sidebar_collapsed(false),
                    RailHit::Project(i) => {
                        self.activate(i);
                        self.focus = Focus::Main;
                    }
                    RailHit::Agents => {
                        self.set_sidebar_collapsed(false);
                        self.expand_card(Card::Agents);
                        if self.agents_panel_visible() {
                            self.focus = Focus::Sidebar;
                            self.section = Section::Agents;
                        }
                    }
                    RailHit::Git => {
                        self.set_sidebar_collapsed(false);
                        self.expand_card(Card::Git);
                        self.focus = Focus::Sidebar;
                        self.section = Section::Changes;
                    }
                }
                return;
            }
            if let Some((card, _)) = self.hit.card_titles.iter().find(|(_, r)| inside(r)).copied() {
                self.toggle_card(card);
                return;
            }
        }
        let pane_at = self.hit.panes.iter().find(|(_, r)| inside(r)).map(|(id, r)| (*id, *r));
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Middle) if self.hit.tabs.iter().any(|(_, r)| inside(r)) => {
                if let Some((i, _)) = self.hit.tabs.iter().find(|(_, r)| inside(r)) {
                    let i = *i;
                    self.close_tab(i, true);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some((i, _)) = self.hit.tab_close.iter().find(|(_, r)| inside(r)) {
                    let i = *i;
                    self.last_tab_click = None;
                    return self.close_tab(i, true);
                }
                if let Some((i, _)) = self.hit.tabs.iter().find(|(_, r)| inside(r)) {
                    let i = *i;
                    let is_term = self
                        .project()
                        .and_then(|p| p.tabs.get(i))
                        .is_some_and(|t| matches!(t, Tab::Term { .. }));
                    let is_double = is_term
                        && self
                            .last_tab_click
                            .is_some_and(|(prev, at)| prev == i && at.elapsed() <= TAB_DOUBLE_CLICK);
                    self.select_tab(i);
                    if is_double {
                        self.last_tab_click = None;
                        self.open_rename_tab(i);
                    } else {
                        self.last_tab_click = Some((i, Instant::now()));
                        self.drag = Some(Drag::Tab { index: i, dragged: false, last_x: x });
                    }
                    return;
                }
                self.last_tab_click = None;
                if self.hit.new_tab.is_some_and(|r| inside(&r)) {
                    return self.new_tab(None);
                }
                if let Some((i, _)) = self.hit.projects.iter().find(|(_, r)| inside(r)) {
                    let i = *i;
                    self.section = Section::Projects;
                    self.activate(i);
                    return;
                }
                if let Some((main, _)) = self.hit.worktree_groups.iter().find(|(_, r)| inside(r)).cloned() {
                    self.section = Section::Projects;
                    self.toggle_worktree_group(&main);
                    return;
                }
                if let Some((main, _)) = self.hit.branch_groups.iter().find(|(_, r)| inside(r)).cloned() {
                    self.section = Section::Projects;
                    self.toggle_branch_group(&main);
                    return;
                }
                if let Some((main, name, _)) = self.hit.branches.iter().find(|(_, _, r)| inside(r)).cloned() {
                    self.section = Section::Projects;
                    self.run_branch_action(&main, &name, None);
                    return;
                }
                if let Some((i, _)) = self.hit.agents.iter().find(|(_, r)| inside(r)) {
                    let i = *i;
                    self.focus = Focus::Sidebar;
                    self.section = Section::Agents;
                    self.sel_agent = i;
                    let now = util::now_secs();
                    let chosen = self.project().and_then(|p| p.visible_agents(now).get(i).cloned().cloned());
                    if let Some(agent) = chosen {
                        self.open_agent(agent);
                    }
                    return;
                }
                if self.hit.viewer_close.is_some_and(|r| inside(&r)) {
                    return self.close_viewer();
                }
                if self.hit.viewer_area.is_some_and(|r| inside(&r)) {
                    self.focus = Focus::Viewer;
                    self.start_text_selection(&mouse);
                    return;
                }
                if self.start_text_selection(&mouse) {
                    return;
                }
                if let Some((tab, _)) = self.hit.git_tabs.iter().find(|(_, r)| inside(r)).copied() {
                    self.focus = Focus::Sidebar;
                    self.section = Section::Changes;
                    self.set_git_tab(tab);
                    return;
                }
                if let Some((i, _)) = self.hit.files_rows.iter().find(|(_, r)| inside(r)) {
                    let i = *i;
                    self.focus = Focus::Sidebar;
                    self.section = Section::Changes;
                    self.sel_file = i;
                    let rows = self.project().map(|p| p.tree_rows()).unwrap_or_default();
                    self.sel_file_path = rows.get(i).and_then(|r| r.key_path()).map(String::from);
                    self.activate_file_row(i);
                    return;
                }
                if let Some((i, _)) = self.hit.md_rows.iter().find(|(_, r)| inside(r)) {
                    let i = *i;
                    self.focus = Focus::Sidebar;
                    self.section = Section::Changes;
                    self.sel_md = i;
                    self.sel_md_path = self.project().and_then(|p| p.md_rows().get(i).map(|r| r.key(&p.md_files)));
                    self.activate_md_row(i);
                    return;
                }
                if let Some((i, _)) = self.hit.changes.iter().find(|(_, r)| inside(r)) {
                    self.focus = Focus::Sidebar;
                    self.section = Section::Changes;
                    self.sel_change = *i;
                    if let Some(change) = self.selected_change() {
                        self.open_change(change);
                    }
                    return;
                }
                if let Some((i, _)) = self.hit.graph.iter().find(|(_, r)| inside(r)) {
                    self.focus = Focus::Sidebar;
                    self.section = Section::Graph;
                    self.sel_commit = *i;
                    if let Some(commit) = self.project().and_then(|p| p.graph.get(*i)).map(|r| r.commit.clone()) {
                        self.open_commit(commit);
                    }
                    return;
                }
                if self.hit.commit_box.is_some_and(|r| inside(&r)) {
                    return self.open_message(false);
                }
                if self.hit.commit_button.is_some_and(|r| inside(&r)) {
                    return self.run_action(Action::Commit);
                }
                for (area, section) in [
                    (self.hit.projects_area, Section::Projects),
                    (self.hit.agents_area, Section::Agents),
                    (self.hit.changes_area, Section::Changes),
                    (self.hit.graph_area, Section::Graph),
                ] {
                    if inside(&area) && !self.collapsed_cards.contains(&Card::from_section(section)) {
                        self.focus = Focus::Sidebar;
                        self.section = section;
                        return;
                    }
                }
                if let Some((id, _)) = self.hit.scroll_badges.iter().find(|(_, r)| inside(r)).copied() {
                    self.set_active_pane(id);
                    if let Some(pane) = self.panes.get(&id) {
                        pane.scroll_to(Scroll::Bottom);
                    }
                    return;
                }
                if let Some((id, rect)) = pane_at {
                    let col = x - rect.x;
                    let row = y - rect.y;
                    if mouse.modifiers.contains(KeyModifiers::CONTROL) {
                        if let Some(link) = self.panes.get(&id).and_then(|p| p.link_at(col, row)) {
                            self.set_active_pane(id);
                            self.last_click = None;
                            self.open_link(Some(id), link);
                            return;
                        }
                    }
                    self.set_active_pane(id);
                    let shift = mouse.modifiers.contains(KeyModifiers::SHIFT);
                    if !shift && self.forward_mouse(id, rect, 0, false, true, x, y, mouse.modifiers) {
                        // Le programme (ex. Claude Code) gère lui-même sélection et copie.
                        self.last_click = None;
                        self.mouse_target = Some((id, 0));
                    } else if let Some(pane) = self.panes.get_mut(&id) {
                        if shift && pane.selection_extend(col, row) {
                            self.last_click = None;
                            self.selecting = Some(id);
                        } else {
                            let now = Instant::now();
                            let count = click_count(self.last_click, id, col, row, now);
                            self.last_click = Some((id, col, row, now, count));
                            let kind = match count {
                                2 => SelectionType::Semantic,
                                3 => SelectionType::Lines,
                                _ => SelectionType::Simple,
                            };
                            pane.selection_start(col, row, kind);
                            self.selecting = Some(id);
                        }
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if let Some((i, _)) = self.hit.projects.iter().find(|(_, r)| inside(r)).copied() {
                    self.open_project_menu(i, x, y);
                    return;
                }
                if let Some((main, name, _)) = self.hit.branches.iter().find(|(_, _, r)| inside(r)).cloned() {
                    self.open_branch_menu(main, name, x, y);
                    return;
                }
                if let Some((id, rect)) = pane_at {
                    self.set_active_pane(id);
                    let shift = mouse.modifiers.contains(KeyModifiers::SHIFT);
                    if !shift && self.forward_mouse(id, rect, 2, false, true, x, y, mouse.modifiers) {
                        self.mouse_target = Some((id, 2));
                    } else {
                        self.open_context_menu(id, x - rect.x, y - rect.y, x, y);
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Middle) => {
                if let Some((id, rect)) = pane_at {
                    self.set_active_pane(id);
                    let shift = mouse.modifiers.contains(KeyModifiers::SHIFT);
                    if !shift && self.forward_mouse(id, rect, 1, false, true, x, y, mouse.modifiers) {
                        self.mouse_target = Some((id, 1));
                    } else {
                        let text = util::read_primary(&mut self.clipboard)
                            .filter(|t| !t.is_empty())
                            .or_else(|| self.last_selection.clone().filter(|t| !t.is_empty()));
                        if let Some(text) = text {
                            if let Some(pane) = self.panes.get(&id) {
                                pane.paste(&text);
                            }
                        }
                    }
                }
            }
            MouseEventKind::Drag(MouseButton::Left) if self.drag_text_selection(x, y) => {}
            MouseEventKind::Up(MouseButton::Left) if self.end_text_selection() => {}
            MouseEventKind::Drag(button) => {
                if let Some((id, code)) = self.mouse_target {
                    if let Some(rect) = self.pane_rect(id) {
                        self.forward_mouse(id, rect, code, true, true, x, y, mouse.modifiers);
                    }
                } else if let (MouseButton::Left, Some(id)) = (button, self.selecting) {
                    if let Some(rect) = self.hit.panes.iter().find(|(pid, _)| *pid == id).map(|(_, r)| *r) {
                        let col = x.clamp(rect.x, rect.x + rect.width.saturating_sub(1)) - rect.x;
                        let row = y.clamp(rect.y, rect.y + rect.height.saturating_sub(1)) - rect.y;
                        if self.last_click.is_some_and(|(pid, c, r, ..)| pid != id || c != col || r != row) {
                            self.last_click = None;
                        }
                        if let Some(pane) = self.panes.get_mut(&id) {
                            pane.selection_update(col, row);
                        }
                    }
                }
            }
            MouseEventKind::Up(button) => {
                if let Some((id, code)) = self.mouse_target.take() {
                    if let Some(rect) = self.pane_rect(id) {
                        self.forward_mouse(id, rect, code, false, false, x, y, mouse.modifiers);
                    }
                } else if let (MouseButton::Left, Some(id)) = (button, self.selecting.take()) {
                    if let Some(text) = self.panes.get_mut(&id).and_then(|p| p.selection_end()) {
                        self.copy_selection(text);
                    }
                }
            }
            MouseEventKind::Moved => {
                if let Some((id, rect)) = pane_at {
                    if self.panes.get(&id).is_some_and(|p| p.mode().contains(TermMode::MOUSE_MOTION)) {
                        self.forward_mouse(id, rect, 3, true, true, x, y, mouse.modifiers);
                        self.clear_hover_link();
                    } else {
                        self.update_hover_link(id, x - rect.x, y - rect.y);
                    }
                } else {
                    self.clear_hover_link();
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = matches!(mouse.kind, MouseEventKind::ScrollUp);
                if let Some((id, rect)) = pane_at {
                    if self.forward_mouse(id, rect, if up { 64 } else { 65 }, false, true, x, y, mouse.modifiers) {
                        // molette transmise au programme
                    } else if let Some(pane) = self.panes.get(&id) {
                        let mode = pane.mode();
                        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
                            let seq: &[u8] = match (up, mode.contains(TermMode::APP_CURSOR)) {
                                (true, true) => b"\x1bOA",
                                (true, false) => b"\x1b[A",
                                (false, true) => b"\x1bOB",
                                (false, false) => b"\x1b[B",
                            };
                            pane.write(seq.repeat(3));
                        } else {
                            pane.scroll(if up { 3 } else { -3 });
                            self.hover_cell = None;
                            self.update_hover_link(id, x - rect.x, y - rect.y);
                        }
                    }
                } else if self.hit.viewer_area.is_some_and(|r| inside(&r)) {
                    self.scroll_text(Surface::Viewer, up, 3);
                } else if self.hit.doc_area.is_some_and(|r| inside(&r)) {
                    self.scroll_text(Surface::Doc, up, 3);
                } else if self.hit.agent_log_area.is_some_and(|r| inside(&r)) {
                    self.scroll_text(Surface::AgentLog, up, 3);
                } else {
                    for (area, section) in [
                        (self.hit.projects_area, Section::Projects),
                        (self.hit.agents_area, Section::Agents),
                        (self.hit.changes_area, Section::Changes),
                        (self.hit.graph_area, Section::Graph),
                    ] {
                        if inside(&area) && !self.collapsed_cards.contains(&Card::from_section(section)) {
                            let saved = self.section;
                            self.section = section;
                            // Modifications, Fichiers, Markdown : une ligne par cran, comme la palette.
                            let step = if section == Section::Changes { 1 } else { 3 };
                            self.move_selection(if up { -step } else { step });
                            self.section = saved;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl App {
    fn pane_rect(&self, id: PaneId) -> Option<Rect> {
        self.hit.panes.iter().find(|(pid, _)| *pid == id).map(|(_, r)| *r)
    }

    /// Transmet un événement souris au programme du panneau s'il suit la souris ;
    /// renvoie false si le programme ne la suit pas (Sidetty gère alors l'événement).
    #[allow(clippy::too_many_arguments)]
    fn forward_mouse(&self, id: PaneId, rect: Rect, button: u8, motion: bool, pressed: bool, x: u16, y: u16, mods: KeyModifiers) -> bool {
        let Some(pane) = self.panes.get(&id) else { return false };
        let mode = pane.mode();
        if !mode.intersects(TermMode::MOUSE_MODE) {
            return false;
        }
        if motion {
            let dragging = button < 3;
            let wanted = mode.contains(TermMode::MOUSE_MOTION) || (dragging && mode.contains(TermMode::MOUSE_DRAG));
            if !wanted {
                return true;
            }
        }
        let col = x.clamp(rect.x, rect.x + rect.width.saturating_sub(1)) - rect.x;
        let row = y.clamp(rect.y, rect.y + rect.height.saturating_sub(1)) - rect.y;
        if let Some(bytes) = keys::mouse_report(button, motion, pressed, col, row, mods, mode.contains(TermMode::SGR_MOUSE)) {
            pane.write(bytes);
        }
        true
    }

    fn resize_projects(&mut self, height: u16) {
        let max = if self.hit.sidebar_area.height == 0 {
            u16::MAX
        } else {
            crate::ui::max_projects_height(self.hit.sidebar_area.height, self.hit.agents_area.height, &self.collapsed_cards)
        };
        self.projects_height = Some(height.clamp(3, max));
    }

    fn drag_to(&mut self, drag: &Drag, x: u16, y: u16) {
        match drag {
            Drag::Sidebar => {
                let total = self.hit.sidebar_area.width + self.hit.workspace_area.width;
                self.sidebar_width = x.saturating_sub(self.hit.sidebar_area.x).saturating_add(1).clamp(24, total.saturating_sub(30).clamp(24, 120));
            }
            Drag::Projects => self.resize_projects(y.saturating_sub(self.hit.sidebar_area.y).saturating_add(1)),
            Drag::Graph { .. } => {
                let side = self.hit.sidebar_area;
                let height = side.bottom().saturating_sub(y);
                let max = side.height.saturating_sub(self.hit.projects_area.height).saturating_sub(self.hit.agents_area.height).saturating_sub(8).max(3);
                self.graph_height = Some(height.clamp(3, max));
            }
            Drag::Viewer => {
                let ws = self.hit.workspace_area;
                if ws.width >= 61 {
                    let max_v = ws.width.saturating_sub(31).max(30);
                    let w = ws.right().saturating_sub(x).saturating_sub(1).clamp(30, max_v);
                    self.viewer_width = Some(w);
                }
            }
            Drag::Separator(sep) => {
                let split_area = self.hit.split_area;
                if let Some(project) = self.project_mut() {
                    if let Some(Tab::Term { root, .. }) = project.tabs.get_mut(project.active_tab) {
                        if let Some(area) = root.area_at(&sep.path, split_area) {
                            let pos = if sep.dir == Dir::Horizontal { x } else { y };
                            root.drag_separator(sep, area, pos);
                        }
                    }
                }
            }
            Drag::Tab { .. } => {}
        }
        self.dirty = true;
    }
}

fn shift_tab_index_on_remove(idx: usize, removed: usize) -> Option<usize> {
    if removed == idx {
        None
    } else if removed < idx {
        Some(idx - 1)
    } else {
        Some(idx)
    }
}

fn shift_tab_index_on_move(idx: usize, from: usize, to: usize) -> usize {
    if idx == from {
        to
    } else if from < to && idx > from && idx <= to {
        idx - 1
    } else if to < from && idx >= to && idx < from {
        idx + 1
    } else {
        idx
    }
}

/// Première modification git du projet correspondant au fichier canonique `canon`.
/// Ligne du fichier à ouvrir depuis la colonne d'aperçu : la ligne ciblée si elle est
/// visible, sinon la première ligne visible (texte brut) ; None pour le Markdown rendu.
fn viewer_line(viewer: &ViewerState, height: usize) -> Option<usize> {
    let starts = &viewer.line_starts;
    if starts.is_empty() {
        return viewer.target_line;
    }
    if let Some(target) = viewer.target_line {
        if let Some(&row) = starts.get(target.wrapping_sub(1)) {
            if row >= viewer.scroll && row < viewer.scroll + height.max(1) {
                return Some(target);
            }
        }
    }
    Some(starts.partition_point(|&row| row <= viewer.scroll).max(1))
}

fn find_change_for_path(project: &Project, canon: &Path) -> Option<Change> {
    let repo = project.repo.as_ref()?;
    let st = project.status.as_ref()?;
    let repo_canon = repo.root.canonicalize().unwrap_or_else(|_| repo.root.clone());
    let rel_repo = canon.strip_prefix(&repo_canon).ok()?.to_string_lossy().replace('\\', "/");
    st.conflicts
        .iter()
        .chain(&st.staged)
        .chain(&st.unstaged)
        .chain(&st.untracked)
        .find(|c| c.path == rel_repo)
        .cloned()
}

/// Déplace la sélection du menu contextuel en sautant séparateurs et entrées grisées.
fn context_menu_step(items: &[ContextEntry], selected: usize, dir: isize) -> usize {
    let mut idx = selected as isize + dir;
    while idx >= 0 && (idx as usize) < items.len() {
        if matches!(items[idx as usize], ContextEntry::Item { enabled: true, .. }) {
            return idx as usize;
        }
        idx += dir;
    }
    selected
}

/// Compte les clics gauches successifs sur un panneau (1 = simple, 2 = mot, 3 = ligne ;
/// le 4ᵉ repart à 1) si même panneau, même cellule (ou à 1 cellule près) et < 400 ms.
pub(crate) fn click_count(
    prev: Option<(PaneId, u16, u16, Instant, u8)>,
    pane: PaneId,
    col: u16,
    row: u16,
    now: Instant,
) -> u8 {
    if let Some((p_id, p_col, p_row, p_at, p_count)) = prev {
        let close = p_id == pane && p_col.abs_diff(col) <= 1 && p_row.abs_diff(row) <= 1;
        if close && now.saturating_duration_since(p_at) < MULTI_CLICK_WINDOW {
            return (p_count % 3) + 1;
        }
    }
    1
}

/// Traduit la forme de curseur d'Alacritty en séquence crossterm pour le terminal hôte.
pub fn host_cursor_style(style: Option<(CursorShape, bool)>) -> SetCursorStyle {
    match style {
        Some((CursorShape::Block, true)) => SetCursorStyle::BlinkingBlock,
        Some((CursorShape::Block, false)) => SetCursorStyle::SteadyBlock,
        Some((CursorShape::Underline, true)) => SetCursorStyle::BlinkingUnderScore,
        Some((CursorShape::Underline, false)) => SetCursorStyle::SteadyUnderScore,
        Some((CursorShape::Beam, true)) => SetCursorStyle::BlinkingBar,
        Some((CursorShape::Beam, false)) => SetCursorStyle::SteadyBar,
        // Bloc creux = style par défaut du terminal intégré : le programme n'a rien demandé.
        Some((CursorShape::HollowBlock | CursorShape::Hidden, _)) | None => SetCursorStyle::DefaultUserShape,
    }
}

fn find_neighbour(panes: &[(PaneId, Rect)], current: PaneId, dx: i32, dy: i32) -> Option<PaneId> {
    let cur = panes.iter().find(|(id, _)| *id == current).map(|(_, r)| *r)?;
    let (cx, cy) = (cur.x as i32 + cur.width as i32 / 2, cur.y as i32 + cur.height as i32 / 2);
    let mut best: Option<(PaneId, i32)> = None;
    for (id, r) in panes {
        if *id == current {
            continue;
        }
        let (vx, vy) = (r.x as i32 + r.width as i32 / 2 - cx, r.y as i32 + r.height as i32 / 2 - cy);
        let along = vx * dx + vy * dy;
        if along <= 0 {
            continue;
        }
        let score = along + 2 * (vx * dy - vy * dx).abs();
        if best.is_none_or(|(_, s)| score < s) {
            best = Some((*id, score));
        }
    }
    best.map(|(id, _)| id)
}

pub fn filter_branches<'a>(list: &'a [Branch], filter: &str) -> Vec<&'a Branch> {
    let f = filter.trim().to_lowercase();
    list.iter().filter(|b| f.is_empty() || b.name.to_lowercase().contains(&f)).collect()
}

/// Empreinte de l'état git d'un projet : change dès que la branche, le commit,
/// les références ou les fichiers modifiés/non suivis changent (invalide le cache
/// de l'ouverture rapide).
fn git_status_sig(repo: Option<&Repo>, status: Option<&Status>) -> u64 {
    let mut h = DefaultHasher::new();
    repo.map(|r| &r.root).hash(&mut h);
    if let Some(st) = status {
        true.hash(&mut h);
        st.branch.hash(&mut h);
        st.oid.hash(&mut h);
        st.refs_sig.hash(&mut h);
        for list in [&st.conflicts, &st.staged, &st.unstaged, &st.untracked] {
            list.len().hash(&mut h);
            for c in list {
                c.path.hash(&mut h);
                c.code.hash(&mut h);
                c.orig_path.hash(&mut h);
            }
        }
    } else {
        false.hash(&mut h);
    }
    h.finish()
}

fn compute_worktree_mode(branch: &str, branches: &[Branch]) -> AddMode {
    let locals: Vec<&str> = branches.iter().filter(|b| !b.remote).map(|b| b.name.as_str()).collect();
    let remotes: Vec<&str> = branches.iter().filter(|b| b.remote).map(|b| b.name.as_str()).collect();
    worktree::resolve_add_mode(branch, &locals, &remotes)
}

fn default_worktree_folder_text(main_repo: &Path, branch: &str, branches: &[Branch]) -> String {
    let trimmed = branch.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mode = compute_worktree_mode(trimmed, branches);
    let fb = worktree::folder_branch_name(trimmed, mode);
    util::shorten_home(&worktree::default_folder(main_repo, fb))
}

/// Vrai si le projet `path` est ouvert à la racine du dépôt `repo` (et pas dans un sous-dossier).
fn is_repo_root(path: &Path, repo: &Repo) -> bool {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    canon(path) == canon(&repo.root)
}

fn git_dir_mtimes(git_dir: &Path) -> (Option<SystemTime>, Option<SystemTime>) {
    let mtime = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    (mtime(git_dir.to_path_buf()), mtime(git_dir.join("refs/heads")))
}

/// Réponses aux programmes qui demandent les couleurs du terminal (OSC 4/10/11).
fn default_color(index: usize) -> Rgb {
    const ANSI: [(u8, u8, u8); 16] = [
        (0x24, 0x1f, 0x31), (0xe0, 0x1b, 0x24), (0x2e, 0xc2, 0x7e), (0xf5, 0xc2, 0x11),
        (0x35, 0x84, 0xe4), (0xc0, 0x61, 0xcb), (0x33, 0xc7, 0xde), (0xc0, 0xbf, 0xbc),
        (0x5e, 0x5c, 0x64), (0xf6, 0x61, 0x51), (0x57, 0xe3, 0x89), (0xf8, 0xe4, 0x5c),
        (0x62, 0xa0, 0xea), (0xdc, 0x8a, 0xdd), (0x5b, 0xc8, 0xdd), (0xf6, 0xf5, 0xf4),
    ];
    let (r, g, b) = match index {
        0..=15 => ANSI[index],
        256 | 258 => (0xe8, 0xe6, 0xe3), // texte, curseur
        257 => (0x1d, 0x1d, 0x20),       // fond
        16..=231 => {
            let i = index - 16;
            let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            (level(i / 36), level((i / 6) % 6), level(i % 6))
        }
        232..=255 => {
            let v = (8 + (index - 232) * 10) as u8;
            (v, v, v)
        }
        _ => (0x80, 0x80, 0x80),
    };
    Rgb { r, g, b }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn fold_strips_accents_and_case() {
        assert_eq!(fold("Thème Éclair À ÇA"), "theme eclair a ca");
        assert_eq!(fold("Git : Commit"), "git : commit");
    }

    #[test]
    fn filter_entries_matches_words_ignoring_accents_and_case() {
        let entries = || {
            vec![
                Entry { label: "Affichage : thème…".into(), keys: String::new(), action: Action::ThemeMenu },
                Entry { label: "Git : créer un commit".into(), keys: String::new(), action: Action::Commit },
                Entry { label: "Terminal : diviser à droite".into(), keys: String::new(), action: Action::SplitRight },
            ]
        };
        assert_eq!(filter_entries(entries(), "").len(), 3);
        let theme = filter_entries(entries(), "THEME affichage");
        assert_eq!(theme.len(), 1);
        assert_eq!(theme[0].label, "Affichage : thème…");
        let split = filter_entries(entries(), "droite a");
        assert_eq!(split.len(), 1);
        assert_eq!(split[0].label, "Terminal : diviser à droite");
        assert!(filter_entries(entries(), "inexistant").is_empty());
    }

    #[test]
    fn setup_modal_keys_and_clicks_drive_steps_and_cancel() {
        use std::sync::mpsc;

        // Crée un App minimal sans lancer de PTY (args vides, pas d'état sur disque dans ce test :
        // on injecte directement Modal::Setup sur une instance construite avec des champs sûrs).
        let (tx, _rx) = mpsc::channel();
        let now = Instant::now();
        let mut app = App {
            tx,
            projects: Vec::new(),
            active: None,
            panes: HashMap::new(),
            pane_project: HashMap::new(),
            next_pane: 1,
            focus: Focus::Main,
            section: Section::Changes,
            git_tab: GitTab::Changes,
            sel_project: 0,
            sel_agent: 0,
            sel_change: 0,
            sel_file: 0,
            sel_file_path: None,
            sel_md: 0,
            sel_md_path: None,
            sel_commit: 0,
            agent_offset: 0,
            change_offset: 0,
            file_offset: 0,
            md_offset: 0,
            graph_offset: 0,
            modal: Modal::None,
            toast: None,
            sidebar_collapsed: false,
            collapsed_cards: HashSet::new(),
            sidebar_width: 42,
            viewer_width: None,
            all_branches: true,
            busy: 0,
            helix_dl: None,
            diff_split: true,
            pending_editor_target: None,
            ai_busy: false,
            ai_available: false,
            hit: HitMap::default(),
            branch_menu_target: None,
            focused_window: true,
            theme: themes::find("nord"),
            graph_height: None,
            projects_height: None,
            drag: None,
            clipboard: None,
            last_selection: None,
            selecting: None,
            text_selection: None,
            text_clicks: Clicks::default(),
            last_click: None,
            hover_cell: None,
            hover_link: None,
            reported_focus: None,
            wanted_cursor_style: SetCursorStyle::DefaultUserShape,
            mouse_target: None,
            settings: Settings::default(),
            state: State::default(),
            persist: false,
            quit: false,
            dirty: false,
            enhanced_keys: false,
            cell_px: (8, 16),
            window_request: None,
            window_maximized: false,
            last_others_poll: now,
            last_git_watch: now,
            git_watch_state: None,
            agents_inflight: false,
            last_agents_poll: now,
            last_agents_all_poll: now,
            last_agents_cleanup: now,
            last_agents_anim: now,
            stop_requests: HashMap::new(),
            last_files_poll: now,
            last_md_poll: now,
            last_viewer_check: now,
            last_cmd_watch: now,
            last_activity_frame: now,
            last_tab_click: None,
            update: UpdateState::default(),
            nested_queue: VecDeque::new(),
        };

        let items = vec![setup::InstructionItem {
            label: "Codex",
            path: PathBuf::from("/tmp/nonexistent-codex.md"),
            already_added: false,
            checked: false,
        }];
        app.modal = Modal::Setup(Box::new(SetupState::new(
            true,
            None,
            i18n::Lang::Fr,
            i18n::Lang::Fr,
            Some("nord".into()),
            true,
            themes::all(),
            items,
            None,
            setup::collect_editor_choices(&|p| p == "nvim"),
            Some("nvim".into()),
            Some("ubuntu".into()),
        )));

        let press = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);

        // Étape 1 → Étape 2 → changement de thème en aperçu → Étape 3 → coche/décoche.
        app.handle_key(press(KeyCode::Char('j'))); // Français
        app.handle_key(press(KeyCode::Enter)); // → Theme
        app.handle_key(press(KeyCode::Up)); // change de thème
        let previewed = app.theme.as_ref().map(|t| t.id.clone());
        assert_ne!(previewed.as_deref(), Some("nord"));

        app.handle_key(press(KeyCode::Enter)); // → Agents
        app.handle_key(press(KeyCode::Down)); // sélectionne Codex
        app.handle_key(press(KeyCode::Char(' '))); // coche Codex
        if let Modal::Setup(ref s) = app.modal {
            assert_eq!(s.step, setup::Step::Agents);
            assert!(s.instruction_items[0].checked);
        } else {
            panic!("Modal::Setup attendue");
        }

        // Retour arrière → Theme, puis clic sur le bouton Suivant via HitMap.
        app.handle_key(press(KeyCode::Backspace));
        if let Modal::Setup(ref s) = app.modal {
            assert_eq!(s.step, setup::Step::Theme);
        }
        app.hit.setup_actions.push((SetupAction::NextOrStart, Rect::new(10, 10, 8, 1)));
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 12,
            row: 10,
            modifiers: KeyModifiers::NONE,
        });
        if let Modal::Setup(ref s) = app.modal {
            assert_eq!(s.step, setup::Step::Agents);
        }

        // Étape 4 (Éditeur) : sélection au clavier puis passage à Prêt et retour.
        app.handle_key(press(KeyCode::Enter)); // → Editor
        app.handle_key(press(KeyCode::Down)); // Helix (absent)
        if let Modal::Setup(ref s) = app.modal {
            assert_eq!(s.step, setup::Step::Editor);
            assert_eq!(s.editor_idx, 1);
            assert!(s.helix_install_needed());
        }
        app.handle_key(press(KeyCode::Enter)); // → Opening (clic sur un fichier)
        if let Modal::Setup(ref s) = app.modal {
            assert_eq!(s.step, setup::Step::Opening);
            assert!(!s.open_in_editor, "aperçu par défaut");
        }
        app.handle_key(press(KeyCode::Enter)); // → Ready
        if let Modal::Setup(ref s) = app.modal {
            assert_eq!(s.step, setup::Step::Ready);
        }

        // Quitter avec Alt+Maj+Q pendant l'assistant : annule les aperçus sans marquer setup_done.
        app.handle_key(KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::ALT | KeyModifiers::SHIFT));
        assert!(app.quit);
        assert!(!app.state.setup_done);
        assert_eq!(app.theme.as_ref().map(|t| t.id.as_str()), Some("nord"));
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn menu_labels(app: &App) -> Vec<&'static str> {
        match &app.modal {
            Modal::ContextMenu { items, .. } => items
                .iter()
                .filter_map(|it| match it {
                    ContextEntry::Item { label, .. } => Some(*label),
                    ContextEntry::Separator => None,
                })
                .collect(),
            _ => panic!("menu contextuel attendu"),
        }
    }

    #[test]
    fn right_click_on_a_project_opens_its_menu_and_acts_on_it() {
        let mut app = test_app_with_projects();
        app.hit.projects = vec![(0, Rect::new(1, 3, 30, 1)), (1, Rect::new(1, 4, 30, 1))];
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: 5,
            row: 4,
            modifiers: KeyModifiers::NONE,
        });
        // Le clic droit active le projet cliqué (le second), puis ouvre son menu.
        assert_eq!(app.active, Some(1));
        let labels = menu_labels(&app);
        assert_eq!(labels.first(), Some(&"Nouveau terminal"));
        assert!(labels.contains(&"Rechercher dans ce projet…"));
        assert!(!labels.contains(&"Nouveau worktree…"), "pas de worktree hors d'un dépôt Git");
        let Modal::ContextMenu { pane, items, .. } = &app.modal else { unreachable!() };
        assert!(pane.is_none());
        assert!(matches!(items[0], ContextEntry::Item { shortcut: "Alt+Maj+T", .. }));

        // « Retirer de la liste » demande confirmation pour ce projet-là.
        let idx = items
            .iter()
            .position(|it| matches!(it, ContextEntry::Item { action: ContextAction::ProjectRemove, .. }))
            .unwrap();
        if let Modal::ContextMenu { selected, .. } = &mut app.modal {
            *selected = idx;
        }
        app.handle_key(press(KeyCode::Enter));
        assert!(matches!(&app.modal, Modal::Confirm { action: Pending::RemoveProject(p), .. } if p == Path::new("/tmp/beta")));
    }

    #[test]
    fn space_opens_the_project_menu_from_the_keyboard() {
        let mut app = test_app_with_projects();
        app.projects[1].worktree_of = Some(PathBuf::from("/tmp/alpha"));
        app.focus = Focus::Sidebar;
        app.section = Section::Projects;
        app.sel_project = 1;
        app.handle_key(press(KeyCode::Char(' ')));
        assert_eq!(app.active, Some(1));
        assert!(menu_labels(&app).contains(&"Supprimer ce worktree…"));
        app.handle_key(press(KeyCode::Esc));
        assert!(matches!(app.modal, Modal::None));
    }

    #[test]
    fn worktree_group_folds_and_unfolds_from_the_keyboard() {
        let mut app = test_app_with_projects();
        let main = PathBuf::from("/tmp/alpha");
        for name in ["alpha-a", "alpha-b"] {
            let mut wt = Project::new(PathBuf::from(format!("/tmp/{name}")));
            wt.worktree_of = Some(main.clone());
            app.projects.insert(1, wt);
        }
        // Replié par défaut : alpha, « worktrees (2) », beta.
        let rows = app.project_rows();
        assert_eq!(rows.len(), 3);
        assert!(matches!(&rows[1], ProjectRow::Worktrees { count: 2, expanded: false, .. }));

        app.focus = Focus::Sidebar;
        app.section = Section::Projects;
        app.sel_project = 1;
        app.handle_key(press(KeyCode::Enter));
        assert_eq!(app.project_rows().len(), 5, "déplié");
        assert_eq!(app.sel_project, 1, "la ligne de groupe reste sélectionnée");

        // Replier depuis un worktree sélectionné : la sélection revient sur la ligne de groupe.
        app.sel_project = 3;
        app.toggle_worktree_group(&main);
        assert_eq!(app.project_rows().len(), 3);
        assert_eq!(app.sel_project, 1);
    }

    #[test]
    fn project_selection_survives_worktrees_joining_their_group() {
        // Au démarrage, les worktrees ne sont pas encore reconnus : une ligne par projet.
        let status_for = |app: &App, project: &str, of: Option<&str>| GitMsg::Status {
            project: app.projects[app.project_index(Path::new(project)).unwrap()].id,
            repo: Some(Repo {
                root: PathBuf::from(project),
                git_dir: PathBuf::from(format!("{project}/.git")),
                worktree_of: of.map(PathBuf::from),
            }),
            status: None,
            worktrees: None,
            branches: None,
            cost: Duration::from_millis(1),
        };
        let setup = |active: usize| {
            let mut app = test_app_with_projects();
            for name in ["alpha-b", "alpha-a"] {
                app.projects.insert(1, Project::new(PathBuf::from(format!("/tmp/{name}"))));
            }
            app.active = Some(active);
            app.sel_project = active;
            app
        };

        // Projet actif après le groupe : il garde sa ligne, et le cadre ne défile pas dans le vide.
        let mut app = setup(3);
        app.handle_git(status_for(&app, "/tmp/alpha-a", Some("/tmp/alpha")));
        app.handle_git(status_for(&app, "/tmp/alpha-b", Some("/tmp/alpha")));
        assert_eq!(app.project_rows().len(), 3, "alpha, worktrees (2), beta");
        assert_eq!(app.project_rows()[app.sel_project], ProjectRow::Project(3));

        // Projet actif dans le groupe : le groupe se déplie pour le montrer.
        let mut app = setup(2);
        app.handle_git(status_for(&app, "/tmp/alpha-a", Some("/tmp/alpha")));
        app.handle_git(status_for(&app, "/tmp/alpha-b", Some("/tmp/alpha")));
        assert_eq!(app.project_rows().len(), 5);
        assert_eq!(app.project_rows()[app.sel_project], ProjectRow::Project(2));
    }

    #[test]
    fn notification_click_cancels_cross_project_actions_and_keeps_drafts() {
        let mut app = test_app_with_projects();
        for project in &mut app.projects {
            project.tabs.push(dummy_doc_tab("doc"));
        }
        app.ask_discard(vec![Change { path: "file".into(), group: Group::Untracked, code: 'U', orig_path: None }]);
        assert!(matches!(app.modal, Modal::Confirm { .. }));
        app.handle(AppEvent::NotificationClicked("/tmp/beta".into()));
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(app.active, Some(1));
        app.set_modal(Modal::Message { input: TextInput::new("draft"), amend: false });
        app.handle(AppEvent::NotificationClicked("/tmp/alpha".into()));
        assert_eq!(app.projects[1].draft, "draft");
        assert!(matches!(app.modal, Modal::None));
    }

    #[test]
    fn project_alerts_follow_settings_and_disambiguate_names() {
        let mut app = test_app_with_projects();
        app.projects.push(Project::new("/work/alpha".into()));
        assert_eq!(app.alert_label(0), "tmp/alpha");
        assert_eq!(app.alert_label(1), "beta");
        app.alert(1, "bell".into(), true);
        assert!(app.toast.is_none());
        app.alert(0, "first".into(), false);
        app.alert(0, "bell".into(), true);
        assert_eq!(app.toast.take().unwrap().0, "first");
        app.settings.notifications = crate::config::Notifications::Off;
        app.alert(0, "ignored".into(), false);
        assert!(app.toast.is_none());
    }

    #[test]
    fn worktrees_created_outside_sidetty_appear_under_their_repo() {
        let mut app = test_app_with_projects();
        let tmp = std::env::temp_dir().join(format!("sidetty-wt-discovery-{}", std::process::id()));
        let wt = tmp.join("acme-api-agent");
        std::fs::create_dir_all(&wt).unwrap();
        let wt = wt.canonicalize().unwrap();
        let main = PathBuf::from("/tmp/alpha");
        let id = app.projects[0].id;
        let status = |found: Vec<PathBuf>| GitMsg::Status {
            project: id,
            repo: None,
            status: None,
            worktrees: Some(found),
            branches: None,
            cost: Duration::from_millis(1),
        };
        let paths = |app: &App| app.projects.iter().map(|p| p.path.clone()).collect::<Vec<_>>();

        // Ajouté sous son dépôt, sans changer le projet actif.
        app.handle_git(status(vec![wt.clone()]));
        assert_eq!(paths(&app), vec![main.clone(), wt.clone(), PathBuf::from("/tmp/beta")]);
        assert_eq!(app.projects[1].worktree_of.as_deref(), Some(main.as_path()));
        assert_eq!(app.active, Some(0));

        // Retiré à la main : n'est plus réajouté.
        app.projects.remove(1);
        app.state.hidden_worktrees.push(wt.clone());
        app.handle_git(status(vec![wt.clone()]));
        assert_eq!(app.projects.len(), 2);

        // Réaffiché, puis retiré tout seul quand le worktree disparaît.
        app.state.hidden_worktrees.clear();
        app.handle_git(status(vec![wt.clone()]));
        assert_eq!(app.projects.len(), 3);
        app.active = Some(2);
        std::fs::remove_dir_all(&tmp).unwrap();
        app.handle_git(status(Vec::new()));
        assert_eq!(paths(&app), vec![main.clone(), PathBuf::from("/tmp/beta")]);
        assert_eq!(app.active, Some(1), "le projet actif reste le même après le retrait");
    }

    /// Réponse reçue par le lanceur à l'autre bout du flux.
    fn nested_reply(client: &mut UnixStream) -> Option<nested::Choice> {
        use std::io::Read;
        client.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut buf = String::new();
        let _ = client.read_to_string(&mut buf);
        nested::decode_reply(&buf)
    }

    #[test]
    fn nested_launch_asks_where_the_launcher_runs_and_remembers_the_choice() {
        let request = || nested::Request { v: 1, dirs: vec![PathBuf::from("/tmp/acme-api")] };

        // La fenêtre s'ouvre sur « Dans ce terminal » ; Entrée répond, sans toucher aux projets.
        let mut app = test_app_with_projects();
        let (host, mut client) = UnixStream::pair().unwrap();
        app.handle(AppEvent::NestedLaunch(request(), Some(host)));
        assert!(matches!(app.modal, Modal::NestedLaunch { selected: nested::Choice::Here, remember: false, .. }));
        app.handle_key(press(KeyCode::Enter));
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(nested_reply(&mut client), Some(nested::Choice::Here));
        assert_eq!(app.projects.len(), 2, "le lanceur tourne dans son terminal, l'hôte n'ouvre rien");
        assert_eq!(app.settings.nested_launch, nested::Policy::Ask, "rien de mémorisé");

        // Nouvelle fenêtre, mémorisée : la demande suivante reçoit la réponse sans fenêtre.
        let mut app = test_app_with_projects();
        let (host, mut client) = UnixStream::pair().unwrap();
        app.handle(AppEvent::NestedLaunch(request(), Some(host)));
        app.handle_key(press(KeyCode::Right));
        app.handle_key(press(KeyCode::Char(' ')));
        assert!(matches!(app.modal, Modal::NestedLaunch { selected: nested::Choice::Window, remember: true, .. }));
        app.handle_key(press(KeyCode::Enter));
        assert_eq!(nested_reply(&mut client), Some(nested::Choice::Window));
        assert_eq!(app.settings.nested_launch, nested::Policy::Window);
        let (host, mut client) = UnixStream::pair().unwrap();
        app.handle(AppEvent::NestedLaunch(request(), Some(host)));
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(nested_reply(&mut client), Some(nested::Choice::Window));

        // « Dans ce terminal » mémorisé : même chose.
        let mut app = test_app_with_projects();
        let ask_again = |app: &App| {
            app.palette_entries(PaletteKind::Commands).iter().any(|e| matches!(e.action, Action::NestedAskAgain))
        };
        assert!(!ask_again(&app), "rien à oublier : pas de commande");
        app.settings.nested_launch = nested::Policy::Here;
        let (host, mut client) = UnixStream::pair().unwrap();
        app.handle(AppEvent::NestedLaunch(request(), Some(host)));
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(nested_reply(&mut client), Some(nested::Choice::Here));
        // La palette fait oublier ce choix : la question revient.
        assert!(ask_again(&app));
        app.run_action(Action::NestedAskAgain);
        assert_eq!(app.settings.nested_launch, nested::Policy::Ask);
        assert!(!ask_again(&app));
        let (host, _client) = UnixStream::pair().unwrap();
        app.handle(AppEvent::NestedLaunch(request(), Some(host)));
        assert!(matches!(app.modal, Modal::NestedLaunch { .. }));

        // Échap : annulé.
        let mut app = test_app_with_projects();
        let (host, mut client) = UnixStream::pair().unwrap();
        app.handle(AppEvent::NestedLaunch(request(), Some(host)));
        app.handle_key(press(KeyCode::Esc));
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(nested_reply(&mut client), Some(nested::Choice::Cancel));

        // Une autre fenêtre est ouverte (ajout de projet) : la demande attend qu'elle se ferme.
        let mut app = test_app_with_projects();
        app.modal = Modal::AddProject { input: TextInput::default() };
        let (host, _client) = UnixStream::pair().unwrap();
        app.handle(AppEvent::NestedLaunch(request(), Some(host)));
        assert!(matches!(app.modal, Modal::AddProject { .. }));
        app.modal = Modal::None;
        app.tick();
        assert!(matches!(app.modal, Modal::NestedLaunch { .. }));
    }

    #[test]
    fn update_popup_shows_a_newer_release_and_can_be_skipped() {
        let mut app = test_app_with_projects();
        app.handle(AppEvent::UpdateChecked(Some(Release { version: "0.0.1".into(), url: update::release_url("0.0.1") })));
        assert!(app.update.release.is_none(), "version plus ancienne : rien à proposer");
        let newer = Release { version: "999.0.0".into(), url: update::release_url("999.0.0") };
        app.handle(AppEvent::UpdateChecked(Some(newer.clone())));
        assert_eq!(app.update.release.as_ref(), Some(&newer));
        assert!(app.update.popup);
        let labels: Vec<String> = app.palette_entries(PaletteKind::Commands).into_iter().map(|e| e.label).collect();
        assert!(labels.iter().any(|l| l.contains("999.0.0")), "{labels:?}");
        app.update_button(UpdateButton::Close);
        assert!(!app.update.popup);
        assert!(app.update.release.is_some(), "× ferme la bulle, la palette garde les commandes");
        app.update_button(UpdateButton::Skip);
        assert!(app.update.release.is_none());
        assert!(!app.palette_entries(PaletteKind::Commands).iter().any(|e| e.label.contains("999.0.0")));
    }

    pub(crate) fn test_app_with_projects() -> App {
        use std::sync::mpsc;

        let (tx, _rx) = mpsc::channel();
        let now = Instant::now();
        let mut p1 = Project::new(PathBuf::from("/tmp/alpha"));
        p1.discovered = true;
        let mut p2 = Project::new(PathBuf::from("/tmp/beta"));
        p2.discovered = true;
        App {
            tx,
            projects: vec![p1, p2],
            active: Some(0),
            panes: HashMap::new(),
            pane_project: HashMap::new(),
            next_pane: 1,
            focus: Focus::Main,
            section: Section::Projects,
            git_tab: GitTab::Changes,
            sel_project: 0,
            sel_agent: 0,
            sel_change: 0,
            sel_file: 0,
            sel_file_path: None,
            sel_md: 0,
            sel_md_path: None,
            sel_commit: 0,
            agent_offset: 0,
            change_offset: 0,
            file_offset: 0,
            md_offset: 0,
            graph_offset: 0,
            modal: Modal::None,
            toast: None,
            sidebar_collapsed: false,
            collapsed_cards: HashSet::new(),
            sidebar_width: 42,
            viewer_width: None,
            all_branches: true,
            busy: 0,
            helix_dl: None,
            diff_split: true,
            pending_editor_target: None,
            ai_busy: false,
            ai_available: false,
            hit: HitMap::default(),
            branch_menu_target: None,
            focused_window: true,
            theme: None,
            graph_height: None,
            projects_height: None,
            drag: None,
            clipboard: None,
            last_selection: None,
            selecting: None,
            text_selection: None,
            text_clicks: Clicks::default(),
            last_click: None,
            hover_cell: None,
            hover_link: None,
            reported_focus: None,
            wanted_cursor_style: SetCursorStyle::DefaultUserShape,
            mouse_target: None,
            settings: Settings::default(),
            state: State::default(),
            persist: false,
            quit: false,
            dirty: false,
            enhanced_keys: false,
            cell_px: (8, 16),
            window_request: None,
            window_maximized: false,
            last_others_poll: now,
            last_git_watch: now,
            git_watch_state: None,
            agents_inflight: false,
            last_agents_poll: now,
            last_agents_all_poll: now,
            last_agents_cleanup: now,
            last_agents_anim: now,
            stop_requests: HashMap::new(),
            last_files_poll: now,
            last_md_poll: now,
            last_viewer_check: now,
            last_cmd_watch: now,
            last_activity_frame: now,
            last_tab_click: None,
            update: UpdateState::default(),
            nested_queue: VecDeque::new(),
        }
    }

    #[test]
    fn tab_cycle_skips_collapsed_cards() {
        let mut collapsed = HashSet::new();
        assert_eq!(next_section(Section::Projects, false, &collapsed, true), Some(Section::Changes));
        assert_eq!(next_section(Section::Projects, true, &collapsed, true), Some(Section::Agents));
        assert_eq!(next_section(Section::Changes, false, &collapsed, false), Some(Section::Projects));

        collapsed.insert(Card::Projects);
        assert_eq!(next_section(Section::Graph, false, &collapsed, true), Some(Section::Changes));
        assert_eq!(next_section(Section::Changes, false, &collapsed, false), Some(Section::Graph));

        collapsed.insert(Card::Agents);
        assert_eq!(next_section(Section::Graph, true, &collapsed, true), Some(Section::Changes));
        assert_eq!(next_section(Section::Changes, true, &collapsed, false), Some(Section::Graph));

        collapsed.insert(Card::Git);
        collapsed.insert(Card::Graph);
        assert_eq!(next_section(Section::Projects, true, &collapsed, true), None);
    }

    #[test]
    fn project_panel_drag_shortcuts_collapse_and_reset() {
        let mut app = test_app_with_projects();
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        term.draw(|frame| app.render(frame)).unwrap();
        assert_eq!(app.hit.projects_area.height, 4);
        let grip = app.hit.projects_border.unwrap();
        let mouse = |kind, dy| MouseEvent {
            kind, column: grip.x + 4, row: grip.y + dy, modifiers: KeyModifiers::NONE,
        };
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 0));
        app.handle_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), 9));
        app.handle_mouse(mouse(MouseEventKind::Up(MouseButton::Left), 9));
        assert_eq!(app.state.projects_height, Some(13));
        term.draw(|frame| app.render(frame)).unwrap();
        assert_eq!(app.hit.projects_area.height, 13);

        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::ALT | KeyModifiers::SHIFT));
        assert_eq!(app.state.projects_height, Some(11));
        app.run_action(Action::ToggleCard(Card::Projects));
        term.draw(|frame| app.render(frame)).unwrap();
        assert_eq!(app.hit.projects_area.height, 1);
        assert!(app.hit.projects_border.is_none());
        app.handle_key(KeyEvent::new(KeyCode::Char('J'), KeyModifiers::ALT));
        term.draw(|frame| app.render(frame)).unwrap();
        assert_eq!(app.hit.projects_area.height, 13);
        app.run_action(Action::ProjectsHeight(0));
        term.draw(|frame| app.render(frame)).unwrap();
        assert_eq!(app.state.projects_height, None);
        assert_eq!(app.hit.projects_area.height, 4);
    }

    #[test]
    fn removing_a_background_project_preserves_the_active_session() {
        for removed in [0, 2] {
            let mut app = test_app_with_projects();
            app.projects.push(Project::new("/tmp/third".into()));
            app.active = Some(1);
            app.projects[1].tabs.push(dummy_doc_tab("doc"));
            app.sel_commit = 7;
            let path = app.projects[removed].path.clone();
            app.remove_project(&path);
            assert_eq!(app.project().unwrap().name, "beta");
            assert_eq!(app.sel_commit, 7);
            assert_eq!(app.selected_project_row(), app.active.map(ProjectRow::Project));
            assert!(app.panes.is_empty());
        }
    }

    #[test]
    fn late_git_results_cannot_overwrite_a_new_draft_or_a_reopened_project() {
        let mut app = test_app_with_projects();
        let project = app.projects[0].id;
        let generated = || GitMsg::AiMessage { project, submitted: "old".into(), result: Ok("generated".into()) };
        app.projects[0].draft = "old".into();
        app.set_modal(Modal::Message { input: TextInput::new("editing"), amend: true });
        app.handle_git(generated());
        assert!(matches!(&app.modal, Modal::Message { input, amend: true } if input.text == "editing"));
        assert_eq!(app.projects[0].draft, "old");
        app.error("Git", "error");
        assert_eq!(app.projects[0].draft, "editing");
        app.set_modal(Modal::None);
        app.projects[0].draft = "new".into();
        let committed = || GitMsg::Done {
            project, desc: String::new(), result: Ok(String::new()), success: None, submitted: Some("old".into()),
        };
        app.handle_git(committed());
        assert_eq!(app.projects[0].draft, "new");
        app.projects[0].draft = "old".into();
        app.handle_git(committed());
        assert!(app.projects[0].draft.is_empty());

        app.projects[0] = Project::new(app.projects[0].path.clone());
        app.projects[0].draft = "old".into();
        app.handle_git(generated());
        app.handle_git(committed());
        app.handle_git(GitMsg::Status {
            project, repo: None, status: None, worktrees: None, branches: None, cost: Duration::ZERO,
        });
        assert_eq!(app.projects[0].draft, "old");
        assert!(!app.projects[0].discovered);
        app.handle_git(GitMsg::WorktreeRemoved {
            project, main_repo: "/tmp/other".into(), name: "alpha".into(), result: Ok(String::new()),
        });
        assert_eq!(app.projects.len(), 2);
        assert!(matches!(app.modal, Modal::None));
    }

    #[test]
    fn shortcuts_unfold_sidebar_and_target_cards_and_minus_collapses() {
        let mut app = test_app_with_projects();
        // Passage en rail via Alt+Maj+B : focus revient au terminal et état mémorisé.
        app.focus = Focus::Sidebar;
        app.run_action(Action::ToggleSidebar);
        assert!(app.sidebar_collapsed);
        assert!(app.state.sidebar_collapsed);
        assert_eq!(app.focus, Focus::Main);

        // Replier Git puis utiliser Alt+Maj+G déplie la barre ET la carte Git.
        app.collapsed_cards.insert(Card::Git);
        app.run_action(Action::GitPanel);
        assert!(!app.sidebar_collapsed);
        assert!(!app.state.sidebar_collapsed);
        assert!(!app.collapsed_cards.contains(&Card::Git));
        assert_eq!(app.focus, Focus::Sidebar);
        assert_eq!(app.section, Section::Changes);

        // Touche '-' replie la carte active (Git) et passe à la carte dépliée suivante (Graph).
        app.handle_key(KeyEvent::new(KeyCode::Char('-'), KeyModifiers::NONE));
        assert!(app.collapsed_cards.contains(&Card::Git));
        assert_eq!(app.section, Section::Graph);

        // Alt+Maj+F déplie Git et passe sur l'onglet Fichiers.
        app.sidebar_collapsed = true;
        app.run_action(Action::FilesTree);
        assert!(!app.sidebar_collapsed);
        assert!(!app.collapsed_cards.contains(&Card::Git));
        assert_eq!(app.git_tab, GitTab::Files);
        assert_eq!(app.section, Section::Changes);

        // Ouvrir un projet depuis la palette déplie la barre.
        app.sidebar_collapsed = true;
        app.run_action(Action::OpenProject(1));
        assert!(!app.sidebar_collapsed);
        assert_eq!(app.active, Some(1));

        // Alt+Maj+A quand un agent est visible déplie barre et carte Agents.
        let now = util::now_secs();
        app.projects[1].agents.push(agents::Agent {
            key: "a1".into(),
            id: "a1".into(),
            source: agents::AgentSource::Generic,
            name: "Relecture".into(),
            tool: "claude".into(),
            agent_type: None,
            model: None,
            project: PathBuf::from("/tmp/beta"),
            cwd: Some(PathBuf::from("/tmp/beta")),
            command: Vec::new(),
            state: agents::AgentState::Running,
            started_at: now - 5,
            ended_at: None,
            last_activity: now,
            exit_code: None,
            log_path: PathBuf::from("/tmp/nonexistent.log"),
            log_format: agents::LogFormat::Text,
            pid: None,
            pid_start: None,
        });
        app.sidebar_collapsed = true;
        app.collapsed_cards.insert(Card::Agents);
        app.run_action(Action::AgentsFocus);
        assert!(!app.sidebar_collapsed);
        assert!(!app.collapsed_cards.contains(&Card::Agents));
        assert_eq!(app.focus, Focus::Sidebar);
        assert_eq!(app.section, Section::Agents);
    }

    #[test]
    fn mouse_clicks_on_rail_and_card_titles() {
        let mut app = test_app_with_projects();
        // Clic sur le titre Projets replie la carte.
        app.hit.card_titles.push((Card::Projects, Rect::new(0, 0, 20, 1)));
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.collapsed_cards.contains(&Card::Projects));

        // Clic sur la bordure haute du Graphe sans glisser replie le Graphe.
        app.hit.graph_border = Some(Rect::new(0, 20, 20, 1));
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 4,
            row: 20,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: 4,
            row: 20,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.collapsed_cards.contains(&Card::Graph));

        // Clic sur « » » dans le rail déplie la barre.
        app.sidebar_collapsed = true;
        app.hit.rail_items.push((RailHit::Expand, Rect::new(0, 0, 3, 1)));
        app.hit.rail_items.push((RailHit::Git, Rect::new(0, 4, 3, 1)));
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.sidebar_collapsed);

        // Clic sur Git dans le rail déplie la barre, déplie Git et donne le focus à Git.
        app.sidebar_collapsed = true;
        app.collapsed_cards.insert(Card::Git);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1,
            row: 4,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.sidebar_collapsed);
        assert!(!app.collapsed_cards.contains(&Card::Git));
        assert_eq!(app.focus, Focus::Sidebar);
        assert_eq!(app.section, Section::Changes);
    }

    #[test]
    fn click_count_tracks_double_triple_reset_and_boundaries() {
        let t0 = Instant::now();
        let c1 = click_count(None, 1, 10, 5, t0);
        assert_eq!(c1, 1);

        // 2ᵉ clic rapide sur la même cellule ou une cellule voisine → mot (2).
        let t1 = t0 + Duration::from_millis(150);
        let c2 = click_count(Some((1, 10, 5, t0, c1)), 1, 11, 5, t1);
        assert_eq!(c2, 2);

        // 3ᵉ clic rapide → ligne (3).
        let t2 = t1 + Duration::from_millis(200);
        let c3 = click_count(Some((1, 11, 5, t1, c2)), 1, 10, 6, t2);
        assert_eq!(c3, 3);

        // 4ᵉ clic rapide → repart à 1.
        let t3 = t2 + Duration::from_millis(100);
        assert_eq!(click_count(Some((1, 10, 6, t2, c3)), 1, 10, 6, t3), 1);

        // Délai dépassé (≥ 400 ms) → repart à 1.
        let late = t0 + Duration::from_millis(400);
        assert_eq!(click_count(Some((1, 10, 5, t0, 1)), 1, 10, 5, late), 1);

        // Autre cellule (> 1 cellule d'écart) → repart à 1.
        assert_eq!(click_count(Some((1, 10, 5, t0, 1)), 1, 12, 5, t1), 1);
        assert_eq!(click_count(Some((1, 10, 5, t0, 1)), 1, 10, 7, t1), 1);

        // Autre panneau → repart à 1.
        assert_eq!(click_count(Some((1, 10, 5, t0, 1)), 2, 10, 5, t1), 1);
    }

    #[test]
    fn focused_pane_loses_and_regains_focus_around_palette_and_window() {
        let mut app = test_app_with_projects();
        app.projects[0].tabs.push(Tab::Term { root: Node::Leaf(7), active: 7, zoomed: false, done: false, name: None });
        app.projects[0].active_tab = 0;
        app.sync_pane_focus();
        assert_eq!(app.focused_pane(), Some(7));
        assert_eq!(app.reported_focus, Some(7));

        // Ouvrir la palette retire le focus au panneau.
        app.handle(AppEvent::Input(Event::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL))));
        assert!(matches!(app.modal, Modal::Palette { .. }));
        assert_eq!(app.focused_pane(), None);
        assert_eq!(app.reported_focus, None);

        // Refermer la palette avec Échap lui rend le focus.
        app.handle(AppEvent::Input(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))));
        assert!(matches!(app.modal, Modal::None));
        assert_eq!(app.focused_pane(), Some(7));
        assert_eq!(app.reported_focus, Some(7));

        // Perte puis reprise du focus de la fenêtre hôte.
        app.handle(AppEvent::Input(Event::FocusLost));
        assert_eq!(app.focused_pane(), None);
        assert_eq!(app.reported_focus, None);
        app.handle(AppEvent::Input(Event::FocusGained));
        assert_eq!(app.focused_pane(), Some(7));
        assert_eq!(app.reported_focus, Some(7));

        // Focus sur la barre latérale ou sur un onglet document : aucun panneau focalisé.
        app.focus = Focus::Sidebar;
        assert_eq!(app.focused_pane(), None);
        app.focus = Focus::Main;
        app.projects[0].tabs.push(Tab::Doc {
            key: "diff".into(),
            title: "diff".into(),
            subtitle: String::new(),
            lines: Vec::new(),
            scroll: 0,
            loading: false,
            diff: None,
        });
        app.projects[0].active_tab = 1;
        assert_eq!(app.focused_pane(), None);
    }

    #[test]
    fn context_menu_navigation_skips_disabled_and_separators() {
        let items = vec![
            ContextEntry::Item { label: "Copier", shortcut: "", action: ContextAction::Copy, enabled: false },
            ContextEntry::Item { label: "Coller", shortcut: "", action: ContextAction::Paste, enabled: true },
            ContextEntry::Separator,
            ContextEntry::Item { label: "Fermer", shortcut: "", action: ContextAction::ClosePane, enabled: true },
        ];
        // Bloqué en haut sur « Coller » car « Copier » est grisé.
        assert_eq!(context_menu_step(&items, 1, -1), 1);
        // Saute le séparateur pour descendre sur « Fermer ».
        assert_eq!(context_menu_step(&items, 1, 1), 3);
        // Remonte en sautant le séparateur.
        assert_eq!(context_menu_step(&items, 3, -1), 1);
    }

    #[test]
    fn host_cursor_style_maps_all_alacritty_shapes() {
        assert_eq!(host_cursor_style(Some((CursorShape::Block, false))), SetCursorStyle::SteadyBlock);
        assert_eq!(host_cursor_style(Some((CursorShape::Block, true))), SetCursorStyle::BlinkingBlock);
        assert_eq!(host_cursor_style(Some((CursorShape::Underline, false))), SetCursorStyle::SteadyUnderScore);
        assert_eq!(host_cursor_style(Some((CursorShape::Underline, true))), SetCursorStyle::BlinkingUnderScore);
        assert_eq!(host_cursor_style(Some((CursorShape::Beam, false))), SetCursorStyle::SteadyBar);
        assert_eq!(host_cursor_style(Some((CursorShape::Beam, true))), SetCursorStyle::BlinkingBar);
        assert_eq!(host_cursor_style(Some((CursorShape::HollowBlock, true))), SetCursorStyle::DefaultUserShape);
        assert_eq!(host_cursor_style(Some((CursorShape::Hidden, false))), SetCursorStyle::DefaultUserShape);
        assert_eq!(host_cursor_style(None), SetCursorStyle::DefaultUserShape);
    }

    #[test]
    fn long_command_visibility_and_done_mark_lifecycle() {
        let mut app = test_app_with_projects();
        // Projet 0 : deux onglets (onglet 0 avec deux panneaux 1 et 2, onglet 1 avec panneau 3).
        let mut root = Node::Leaf(1);
        root.split(1, 2, Dir::Horizontal);
        app.projects[0].tabs.push(Tab::Term { root, active: 1, zoomed: false, done: false, name: None });
        app.projects[0].tabs.push(Tab::Term { root: Node::Leaf(3), active: 3, zoomed: false, done: false, name: None });
        app.projects[0].active_tab = 0;
        // Projet 1 : un onglet avec panneau 4.
        app.projects[1].tabs.push(Tab::Term { root: Node::Leaf(4), active: 4, zoomed: false, done: false, name: None });
        app.projects[1].active_tab = 0;

        // Visibilité : les deux panneaux de l'onglet actif sont visibles tant que non zoomé.
        assert!(app.is_pane_visible(0, 0, 1));
        assert!(app.is_pane_visible(0, 0, 2));
        assert!(!app.is_pane_visible(0, 1, 3));
        assert!(!app.is_pane_visible(1, 0, 4));

        // Plein écran sur le panneau 1 : le panneau 2 n'est plus visible.
        if let Tab::Term { zoomed, .. } = &mut app.projects[0].tabs[0] {
            *zoomed = true;
        }
        assert!(app.is_pane_visible(0, 0, 1));
        assert!(!app.is_pane_visible(0, 0, 2));

        // Fenêtre sans focus : rien n'est sous les yeux.
        app.focused_window = false;
        assert!(!app.is_pane_visible(0, 0, 1));
        app.focused_window = true;

        // Notification sur un onglet inactif du projet actif : coche + toast, sans changer activity.
        app.notify_command_done(0, 1, "pytest", 75);
        assert!(matches!(app.projects[0].tabs[1], Tab::Term { done: true, .. }));
        assert_eq!(app.projects[0].activity, Activity::None);
        assert!(app.toast.as_ref().is_some_and(|(m, _, _)| m.contains("pytest") && m.contains("1 min 15 s")));

        // Sélectionner l'onglet retire la coche.
        app.select_tab(1);
        assert!(matches!(app.projects[0].tabs[1], Tab::Term { done: false, .. }));

        // Notification sur un autre projet : coche + toast avec nom du projet + Activity::Done.
        app.settings.notifications = crate::config::Notifications::All;
        app.notify_command_done(1, 0, "cargo", 3725);
        assert!(matches!(app.projects[1].tabs[0], Tab::Term { done: true, .. }));
        assert_eq!(app.projects[1].activity, Activity::Done);
        assert!(app.toast.as_ref().is_some_and(|(m, _, _)| m.contains("cargo") && m.contains("beta") && m.contains("1 h 2 min")));

        // Activity::Bell n'est pas écrasée par Activity::Done.
        app.projects[1].activity = Activity::Bell;
        app.notify_command_done(1, 0, "make", 12);
        assert_eq!(app.projects[1].activity, Activity::Bell);

        // Activer le projet 1 retire la coche de son onglet sélectionné.
        app.activate(1);
        assert!(matches!(app.projects[1].tabs[0], Tab::Term { done: false, .. }));
    }

    #[test]
    fn shortcut_action_handles_kitty_and_legacy_forms() {
        let key = |code, mods| KeyEvent::new(code, mods);
        // En protocole kitty, Alt+Maj+t peut arriver en minuscule + ALT|SHIFT ou majuscule + ALT|SHIFT.
        assert!(matches!(
            shortcut_action(&key(KeyCode::Char('t'), KeyModifiers::ALT | KeyModifiers::SHIFT)),
            Some(Action::NewTab)
        ));
        assert!(matches!(
            shortcut_action(&key(KeyCode::Char('T'), KeyModifiers::ALT | KeyModifiers::SHIFT)),
            Some(Action::NewTab)
        ));
        assert!(matches!(
            shortcut_action(&key(KeyCode::Char('H'), KeyModifiers::ALT)),
            Some(Action::Help)
        ));
        // Alt+Maj+X : second raccourci de la palette, quand le bureau garde Ctrl+Espace pour lui.
        assert!(matches!(
            shortcut_action(&key(KeyCode::Char('X'), KeyModifiers::ALT | KeyModifiers::SHIFT)),
            Some(Action::OpenPalette)
        ));
        assert!(shortcut_action(&key(KeyCode::Char('t'), KeyModifiers::ALT)).is_none());
        assert!(shortcut_action(&key(KeyCode::Char('t'), KeyModifiers::ALT | KeyModifiers::SHIFT | KeyModifiers::CONTROL)).is_none());
        assert!(matches!(
            shortcut_action(&key(KeyCode::Left, KeyModifiers::ALT | KeyModifiers::SHIFT)),
            Some(Action::Focus(-1, 0))
        ));
        assert!(matches!(
            shortcut_action(&key(KeyCode::PageDown, KeyModifiers::ALT | KeyModifiers::SHIFT)),
            Some(Action::NextProject)
        ));
    }


    #[test]
    fn terminal_scroll_keys_respect_shift_and_alt_screen() {
        let normal = TermMode::empty();
        let alt = TermMode::ALT_SCREEN;
        let ev = |code, mods| KeyEvent::new(code, mods);

        assert!(matches!(terminal_scroll_key(&ev(KeyCode::PageUp, KeyModifiers::SHIFT), normal), Some(Scroll::PageUp)));
        assert!(matches!(terminal_scroll_key(&ev(KeyCode::PageDown, KeyModifiers::SHIFT), normal), Some(Scroll::PageDown)));
        assert!(matches!(terminal_scroll_key(&ev(KeyCode::Home, KeyModifiers::SHIFT), normal), Some(Scroll::Top)));
        assert!(matches!(terminal_scroll_key(&ev(KeyCode::End, KeyModifiers::SHIFT), normal), Some(Scroll::Bottom)));

        // Écran alternatif : la touche repart au programme.
        assert!(terminal_scroll_key(&ev(KeyCode::PageUp, KeyModifiers::SHIFT), alt).is_none());
        assert!(terminal_scroll_key(&ev(KeyCode::End, KeyModifiers::SHIFT), alt).is_none());

        // Autres modificateurs : rien ne change.
        assert!(terminal_scroll_key(&ev(KeyCode::PageUp, KeyModifiers::NONE), normal).is_none());
        assert!(terminal_scroll_key(&ev(KeyCode::PageUp, KeyModifiers::CONTROL | KeyModifiers::SHIFT), normal).is_none());
        assert!(terminal_scroll_key(&ev(KeyCode::PageUp, KeyModifiers::ALT | KeyModifiers::SHIFT), normal).is_none());

        // Alt+Maj+PgUp/PgDn restent projet précédent/suivant ; Alt+Maj+S ouvre la recherche.
        assert!(matches!(shortcut_action(&ev(KeyCode::PageUp, KeyModifiers::ALT | KeyModifiers::SHIFT)), Some(Action::PrevProject)));
        assert!(matches!(shortcut_action(&ev(KeyCode::PageDown, KeyModifiers::ALT | KeyModifiers::SHIFT)), Some(Action::NextProject)));
        assert!(matches!(shortcut_action(&ev(KeyCode::Char('S'), KeyModifiers::ALT | KeyModifiers::SHIFT)), Some(Action::SearchTerminal)));
        assert!(matches!(shortcut_action(&ev(KeyCode::Char('s'), KeyModifiers::ALT | KeyModifiers::SHIFT)), Some(Action::SearchTerminal)));
    }

    #[test]
    fn search_modal_lifecycle_palette_and_mouse_close() {
        let mut app = test_app_with_projects();

        // Entrée présente dans la palette de commandes.
        let entries = app.palette_entries(PaletteKind::Commands);
        assert!(entries.iter().any(|e| matches!(e.action, Action::SearchTerminal) && e.keys == i18n::tr("Alt+Maj+S")));

        // Sans onglet terminal actif, Alt+Maj+S ne fait rien.
        app.run_action(Action::SearchTerminal);
        assert!(matches!(app.modal, Modal::None));

        // Avec un onglet Doc actif, Alt+Maj+S ne fait rien non plus.
        app.projects[0].tabs.push(Tab::Doc {
            key: "doc".into(),
            title: "Diff".into(),
            subtitle: String::new(),
            lines: Vec::new(),
            scroll: 0,
            loading: false,
            diff: None,
        });
        app.run_action(Action::SearchTerminal);
        assert!(matches!(app.modal, Modal::None));

        // Ouverture sur un onglet terminal (sans PTY : état modal uniquement).
        app.projects[0].tabs.clear();
        app.projects[0].tabs.push(Tab::Term { root: Node::Leaf(42), active: 42, zoomed: false, done: false, name: None });
        app.run_action(Action::SearchTerminal);
        assert!(matches!(app.modal, Modal::Search { pane: 42, .. }));

        // Saisie dans le champ puis Alt+Maj+S : garde le texte sans insérer « S ».
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::ALT | KeyModifiers::SHIFT));
        if let Modal::Search { ref input, .. } = app.modal {
            assert_eq!(input.text, "a");
        } else {
            panic!("Modal::Search attendue");
        }

        // Clic dans la barre : reste ouverte ; clic ailleurs : ferme la barre.
        app.hit.search_bar = Some(Rect::new(10, 20, 40, 1));
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 15,
            row: 20,
            modifiers: KeyModifiers::NONE,
        });
        assert!(matches!(app.modal, Modal::Search { pane: 42, .. }));

        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 15,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert!(matches!(app.modal, Modal::None));
    }

    fn dummy_doc_tab(key: &str) -> Tab {
        Tab::Doc {
            key: key.into(),
            title: key.into(),
            subtitle: String::new(),
            lines: Vec::new(),
            scroll: 0,
            loading: false,
            diff: None,
        }
    }

    #[test]
    fn rename_tab_modal_double_click_and_non_terminal_rejection() {
        let mut app = test_app_with_projects();
        app.projects[0].session_initialized = true;
        app.projects[0].tabs.push(Tab::Term { root: Node::Leaf(1), active: 1, zoomed: false, done: false, name: None });
        app.projects[0].tabs.push(dummy_doc_tab("diff:a"));
        app.projects[0].active_tab = 0;

        // Palette : ouvre la modale sur un onglet terminal.
        app.run_action(Action::RenameTab);
        assert!(matches!(app.modal, Modal::RenameTab { index: 0, .. }));
        for c in "  Serveur API  ".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        if let Tab::Term { name, .. } = &app.projects[0].tabs[0] {
            assert_eq!(name.as_deref(), Some("Serveur API"));
        } else {
            panic!("Tab::Term attendu");
        }
        // Nom sauvegardé dans la session.
        assert_eq!(app.state.sessions["/tmp/alpha"].tabs[0].name.as_deref(), Some("Serveur API"));

        // Double-clic sur l'onglet 0 (< 400 ms) ouvre la modale préremplie.
        app.hit.tabs.push((0, Rect::new(0, 0, 14, 1)));
        let click = MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 4, row: 0, modifiers: KeyModifiers::NONE };
        let up = MouseEvent { kind: MouseEventKind::Up(MouseButton::Left), column: 4, row: 0, modifiers: KeyModifiers::NONE };
        app.handle_mouse(click);
        app.handle_mouse(up);
        assert!(matches!(app.modal, Modal::None));
        app.handle_mouse(click);
        match &app.modal {
            Modal::RenameTab { index: 0, input } => assert_eq!(input.text, "Serveur API"),
            _ => panic!("Modal::RenameTab attendue après double-clic"),
        }
        // Nom vide remet le titre automatique (None).
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        if let Tab::Term { name, .. } = &app.projects[0].tabs[0] {
            assert_eq!(*name, None);
        }

        // Deux clics espacés de > 400 ms ne déclenchent pas le renommage.
        app.last_tab_click = Some((0, Instant::now() - Duration::from_millis(500)));
        app.handle_mouse(click);
        app.handle_mouse(up);
        assert!(matches!(app.modal, Modal::None));

        // Onglet non terminal : toast et pas de modale.
        app.projects[0].active_tab = 1;
        app.toast = None;
        app.run_action(Action::RenameTab);
        assert!(matches!(app.modal, Modal::None));
        assert!(app.toast.as_ref().is_some_and(|(m, _, _)| m == i18n::tr("Seuls les onglets de terminal se renomment")));
    }

    #[test]
    fn move_tab_by_palette_and_mouse_drag() {
        let mut app = test_app_with_projects();
        app.projects[0].session_initialized = true;
        app.projects[0].tabs.push(Tab::Term { root: Node::Leaf(1), active: 1, zoomed: false, done: false, name: Some("A".into()) });
        app.projects[0].tabs.push(dummy_doc_tab("B"));
        app.projects[0].tabs.push(Tab::Term { root: Node::Leaf(2), active: 2, zoomed: false, done: false, name: Some("C".into()) });
        app.projects[0].active_tab = 0;

        // Au bord gauche : rien ne bouge.
        app.run_action(Action::MoveTabLeft);
        assert_eq!(app.projects[0].active_tab, 0);

        // Vers la droite : échange avec B (tous types d'onglets) et reste sélectionné.
        app.run_action(Action::MoveTabRight);
        assert_eq!(app.projects[0].active_tab, 1);
        assert!(matches!(app.projects[0].tabs[0], Tab::Doc { .. }));
        assert!(matches!(&app.projects[0].tabs[1], Tab::Term { name: Some(n), .. } if n == "A"));

        // Glisser l'onglet 1 vers l'onglet 2 à la souris.
        app.hit.tabs = vec![
            (0, Rect::new(0, 0, 8, 1)),
            (1, Rect::new(12, 0, 8, 1)),
            (2, Rect::new(24, 0, 8, 1)),
        ];
        app.handle_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 14, row: 0, modifiers: KeyModifiers::NONE });
        app.handle_mouse(MouseEvent { kind: MouseEventKind::Drag(MouseButton::Left), column: 26, row: 0, modifiers: KeyModifiers::NONE });
        app.handle_mouse(MouseEvent { kind: MouseEventKind::Up(MouseButton::Left), column: 26, row: 0, modifiers: KeyModifiers::NONE });
        assert_eq!(app.projects[0].active_tab, 2);
        assert!(matches!(&app.projects[0].tabs[2], Tab::Term { name: Some(n), .. } if n == "A"));
        // Session mémorisée dans le nouvel ordre (uniquement les onglets terminaux : C puis A, actif = 1).
        let sess = &app.state.sessions["/tmp/alpha"];
        assert_eq!(sess.tabs.len(), 2);
        assert_eq!(sess.tabs[0].name.as_deref(), Some("C"));
        assert_eq!(sess.tabs[1].name.as_deref(), Some("A"));
        assert_eq!(sess.active_tab, 1);
    }

    #[test]
    fn pane_move_and_resize_modes_work_and_exit_cleanly() {
        let mut app = test_app_with_projects();
        app.projects[0].session_initialized = true;
        app.projects[0].tabs.push(Tab::Term { root: Node::Leaf(1), active: 1, zoomed: false, done: false, name: None });
        app.projects[0].active_tab = 0;

        // Un seul panneau : toast, pas de mode.
        app.run_action(Action::MovePaneMode);
        assert!(matches!(app.modal, Modal::None));
        assert!(app.toast.as_ref().is_some_and(|(m, _, _)| m == i18n::tr("Il faut au moins deux panneaux")));

        // Deux panneaux côte à côte.
        let mut root = Node::Leaf(1);
        root.split(1, 2, Dir::Horizontal);
        app.projects[0].tabs[0] = Tab::Term { root, active: 1, zoomed: false, done: false, name: None };
        app.hit.split_area = Rect::new(0, 1, 101, 30);

        // Mode déplacement : flèche droite échange 1 et 2, 1 reste actif, autre touche ignorée, Entrée ferme.
        app.run_action(Action::MovePaneMode);
        assert!(matches!(app.modal, Modal::PaneMode { kind: PaneModeKind::Move, .. }));
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::PaneMode { kind: PaneModeKind::Move, .. }));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        if let Tab::Term { root, active, .. } = &app.projects[0].tabs[0] {
            assert_eq!(root.panes(), vec![2, 1]);
            assert_eq!(*active, 1);
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));

        // Mode redimensionnement : flèche droite agrandit le panneau actif (1, qui est à droite), clic souris ferme et sauvegarde.
        app.run_action(Action::ResizePaneMode);
        assert!(matches!(app.modal, Modal::PaneMode { kind: PaneModeKind::Resize, .. }));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        app.handle_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 10, row: 5, modifiers: KeyModifiers::NONE });
        assert!(matches!(app.modal, Modal::None));
        if let Tab::Term { root: Node::Split { weights, .. }, .. } = &app.projects[0].tabs[0] {
            assert!(weights[1] > weights[0]);
        } else {
            panic!("division attendue");
        }
        assert!(app.state.sessions.contains_key("/tmp/alpha"));
    }

    #[test]
    fn session_preserves_uninitialized_projects_respects_setting_and_cleans_on_remove() {
        let mut app = test_app_with_projects();
        let beta_session = Session {
            active_tab: 0,
            tabs: vec![SessionTab {
                name: Some("Beta".into()),
                active_pane: 0,
                zoomed: false,
                root: state::SessionNode::Pane { cwd: PathBuf::from("/tmp/beta"), program: None },
            }],
        };
        app.state.sessions.insert("/tmp/beta".into(), beta_session.clone());
        app.projects[0].session_initialized = true;
        app.projects[0].tabs.push(Tab::Term { root: Node::Leaf(1), active: 1, zoomed: false, done: false, name: Some("Alpha".into()) });

        // Sauvegarder alpha ne doit pas effacer la session de beta jamais activé.
        app.save_state();
        assert_eq!(app.state.sessions.get("/tmp/beta"), Some(&beta_session));
        assert_eq!(app.state.sessions["/tmp/alpha"].tabs[0].name.as_deref(), Some("Alpha"));

        // Avant activation, avec restore_session = true : restauration éligible une seule fois.
        assert!(app.should_restore_session(1));

        // restore_session = false : refuse de restaurer même si une session valide existe.
        app.settings.restore_session = false;
        assert!(!app.should_restore_session(1));
        assert!(!app.restore_project_session(1));

        // Une fois initialisé (même si tous les onglets sont refermés ensuite), on ne restaure plus.
        app.settings.restore_session = true;
        app.projects[1].session_initialized = true;
        assert!(!app.should_restore_session(1));

        // Session absente ou vide : restore_project_session renvoie false.
        app.state.sessions.insert("/tmp/alpha".into(), Session::default());
        assert!(!app.restore_project_session(0));

        // Retirer beta supprime sa session mémorisée.
        app.remove_project(Path::new("/tmp/beta"));
        assert!(!app.state.sessions.contains_key("/tmp/beta"));
    }

    #[test]
    fn hints_modal_keyboard_prefix_backspace_copy_open_and_cancel() {
        use alacritty_terminal::index::{Column, Line as GridLine, Point};
        use std::fs;

        let dir = std::env::temp_dir().join(format!("sidetty-hints-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/demo.rs"), "fn main() {}\n").unwrap();

        let mut app = test_app_with_projects();
        app.projects[0].path = dir.clone();

        let make_hints = || {
            vec![
                Hint {
                    label: "aa".into(),
                    link: Link {
                        kind: LinkKind::Path,
                        start: 0,
                        end: 16,
                        text: "src/demo.rs".into(),
                        line: Some(12),
                        col: Some(4),
                    },
                    start: Point::new(GridLine(0), Column(0)),
                    end: Point::new(GridLine(0), Column(15)),
                },
                Hint {
                    label: "as".into(),
                    link: Link {
                        kind: LinkKind::Path,
                        start: 0,
                        end: 14,
                        text: "src/demo.rs".into(),
                        line: Some(7),
                        col: None,
                    },
                    start: Point::new(GridLine(1), Column(0)),
                    end: Point::new(GridLine(1), Column(13)),
                },
            ]
        };

        // Préfixe majuscule puis Retour arrière, puis « as » en minuscules → ouvre l'aperçu à la ligne 7.
        app.modal = Modal::Hints { pane: 1, hints: make_hints(), typed: String::new() };
        app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT));
        assert!(matches!(&app.modal, Modal::Hints { typed, .. } if typed == "A"));
        app.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert!(matches!(&app.modal, Modal::Hints { typed, .. } if typed.is_empty()));
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        let viewer = app.projects[0].viewer.as_ref().expect("aperçu attendu");
        assert_eq!(viewer.rel_path, "src/demo.rs");
        assert_eq!(viewer.target_line, Some(7));

        // Maj sur l'une des lettres (« a » puis « A ») → copie la cible complète (:12:4) et toast.
        app.modal = Modal::Hints { pane: 1, hints: make_hints(), typed: String::new() };
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT));
        assert!(matches!(app.modal, Modal::None));
        let toast = app.toast.as_ref().map(|(m, _, _)| m.as_str()).unwrap_or("");
        assert!(toast.contains("src/demo.rs:12:4"), "toast inattendu : {toast}");

        // Touche sans correspondance, Échap et clic souris ferment le mode sans rien ouvrir.
        app.modal = Modal::Hints { pane: 1, hints: make_hints(), typed: String::new() };
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));

        app.modal = Modal::Hints { pane: 1, hints: make_hints(), typed: String::new() };
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));

        app.modal = Modal::Hints { pane: 1, hints: make_hints(), typed: String::new() };
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert!(matches!(app.modal, Modal::None));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_link_dispatches_diff_preview_missing_and_commit() {
        use std::fs;

        let dir = std::env::temp_dir().join(format!("sidetty-open-link-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/modifie.rs"), "fn a() {}\n").unwrap();
        fs::write(dir.join("src/propre.rs"), "fn b() {}\n").unwrap();
        assert!(git::run(&dir, &["init"], None).unwrap().code == 0);
        let repo = Repo::discover(&dir).expect("dépôt git attendu");

        let mut app = test_app_with_projects();
        app.projects[0].path = dir.clone();
        app.projects[0].repo = Some(repo);
        let mut status = git::Status::default();
        status.unstaged.push(Change {
            path: "src/modifie.rs".into(),
            code: 'M',
            group: Group::Unstaged,
            orig_path: None,
        });
        app.projects[0].status = Some(status);

        // Fichier modifié sans numéro de ligne → ouvre le diff.
        app.open_link(
            None,
            Link { kind: LinkKind::Path, start: 0, end: 14, text: "src/modifie.rs".into(), line: None, col: None },
        );
        assert!(matches!(
            app.projects[0].tabs.last(),
            Some(Tab::Doc { key, .. }) if key == "diff:Unstaged:src/modifie.rs"
        ));
        assert!(app.projects[0].viewer.is_none());

        // Même fichier AVEC numéro de ligne → ouvre la colonne d'aperçu à la ligne.
        app.open_link(
            None,
            Link { kind: LinkKind::Path, start: 0, end: 17, text: "src/modifie.rs".into(), line: Some(4), col: None },
        );
        let viewer = app.projects[0].viewer.as_ref().expect("aperçu attendu");
        assert_eq!(viewer.rel_path, "src/modifie.rs");
        assert_eq!(viewer.target_line, Some(4));

        // Fichier introuvable → toast dédié.
        app.open_link(
            None,
            Link { kind: LinkKind::Path, start: 0, end: 9, text: "absent.rs".into(), line: None, col: None },
        );
        let toast = app.toast.as_ref().map(|(m, _, _)| m.as_str()).unwrap_or("");
        assert!(toast.contains("absent.rs"), "toast introuvable attendu : {toast}");

        // Commit hors dépôt git → toast dédié.
        app.projects[0].repo = None;
        app.open_link(
            None,
            Link { kind: LinkKind::Commit, start: 0, end: 7, text: "5a3f9c2".into(), line: None, col: None },
        );
        let toast = app.toast.as_ref().map(|(m, _, _)| m.as_str()).unwrap_or("");
        assert!(toast.contains("5a3f9c2"), "toast commit introuvable attendu : {toast}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn palette_lists_custom_commands_after_editor_open_project() {
        let mut app = test_app_with_projects();
        app.settings.commands = vec![
            crate::config::UserCommand { name: "Docker".into(), run: "lazydocker".into(), placement: Placement::Tab },
            crate::config::UserCommand { name: "Tests".into(), run: "bacon test".into(), placement: Placement::Split },
        ];
        let entries = app.palette_entries(PaletteKind::Commands);
        let mut ed_pos = entries.iter().position(|e| matches!(e.action, Action::EditorOpenProject)).unwrap();
        // « Éditeur : installer Helix… » s'intercale quand Helix n'est pas installé.
        if matches!(entries[ed_pos + 1].action, Action::InstallHelix) {
            ed_pos += 1;
        }
        assert_eq!(entries[ed_pos + 1].label, i18n::trf("Commande : {name}", &[("name", "Docker")]));
        assert_eq!(entries[ed_pos + 1].keys, "");
        assert!(matches!(entries[ed_pos + 1].action, Action::RunCommand(0)));
        assert_eq!(entries[ed_pos + 2].label, i18n::trf("Commande : {name}", &[("name", "Tests")]));
        assert_eq!(entries[ed_pos + 2].keys, "");
        assert!(matches!(entries[ed_pos + 2].action, Action::RunCommand(1)));
    }

    #[test]
    fn quick_open_and_project_search_shortcuts_palette_and_flow() {
        let key = |code, mods| KeyEvent::new(code, mods);
        assert!(matches!(shortcut_action(&key(KeyCode::Char('l'), KeyModifiers::ALT | KeyModifiers::SHIFT)), Some(Action::QuickOpen)));
        assert!(matches!(shortcut_action(&key(KeyCode::Char('L'), KeyModifiers::ALT)), Some(Action::QuickOpen)));
        assert!(matches!(shortcut_action(&key(KeyCode::Char('m'), KeyModifiers::ALT | KeyModifiers::SHIFT)), Some(Action::SearchProject)));
        assert!(matches!(shortcut_action(&key(KeyCode::Char('M'), KeyModifiers::ALT)), Some(Action::SearchProject)));

        let mut app = test_app_with_projects();
        let entries = app.palette_entries(PaletteKind::Commands);
        let md_pos = entries.iter().position(|e| matches!(e.action, Action::FilesMarkdown)).unwrap();
        assert!(matches!(entries[md_pos + 1].action, Action::QuickOpen));
        assert_eq!(entries[md_pos + 1].label, i18n::tr("Fichiers : ouvrir un fichier…"));
        assert_eq!(entries[md_pos + 1].keys, i18n::tr("Alt+Maj+L"));
        assert!(matches!(entries[md_pos + 2].action, Action::SearchProject));
        assert_eq!(entries[md_pos + 2].label, i18n::tr("Fichiers : rechercher dans le projet…"));
        assert_eq!(entries[md_pos + 2].keys, i18n::tr("Alt+Maj+M"));

        // Ouverture rapide : chargement → liste reçue → filtrage + :N → Entrée ouvre l'aperçu à la ligne N.
        let proj_path = app.projects[0].path.clone();
        app.open_quick_open();
        assert!(matches!(app.modal, Modal::QuickOpen { loading: true, .. }));

        app.handle_files(FilesMsg::ProjectFilesListed {
            project: proj_path.clone(),
            files: vec!["README.md".into(), "src/app.rs".into(), "src/ui.rs".into()],
        });
        if let Modal::QuickOpen { loading, ref results, .. } = app.modal {
            assert!(!loading);
            assert_eq!(results.len(), 3);
        } else {
            panic!("Modal::QuickOpen attendue");
        }

        for ch in "app:42".chars() {
            app.handle_key(key(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        let viewer = app.projects[0].viewer.as_ref().expect("aperçu attendu");
        assert_eq!(viewer.rel_path, "src/app.rs");
        assert_eq!(viewer.target_line, Some(42));

        // Cache préservé si le statut git ne change pas, invalidé dès qu'il change.
        let st1 = Status { branch: Some("main".into()), oid: Some("abc".into()), ..Default::default() };
        app.projects[0].git_status_sig = Some(git_status_sig(None, Some(&st1)));
        assert!(app.projects[0].project_files.is_some());
        app.handle_git(GitMsg::Status {
            project: app.projects[0].id,
            repo: None,
            status: Some(Ok(st1.clone())),
            worktrees: None,
            branches: None,
            cost: Duration::from_millis(5),
        });
        assert!(app.projects[0].project_files.is_some(), "cache préservé si état git identique");

        let mut st2 = st1;
        st2.untracked.push(Change { path: "nouveau.rs".into(), code: 'U', group: Group::Untracked, orig_path: None });
        app.handle_git(GitMsg::Status {
            project: app.projects[0].id,
            repo: None,
            status: Some(Ok(st2)),
            worktrees: None,
            branches: None,
            cost: Duration::from_millis(5),
        });
        assert!(app.projects[0].project_files.is_none(), "cache invalidé quand l'état git change");

        // Recherche dans le projet : Ctrl+R bascule regex, résultat reçu, Entrée ouvre l'aperçu à la ligne, Échap annule.
        app.open_project_search();
        if let Modal::ProjectSearch { ref mut engine, .. } = app.modal {
            *engine = Some(SearchEngine::Rg);
        }
        app.handle_key(key(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert!(matches!(app.modal, Modal::ProjectSearch { regex: true, .. }));
        app.handle_key(key(KeyCode::Char('f'), KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::ProjectSearch { pending_at: None, searching: false, .. }));
        app.handle_key(key(KeyCode::Char('n'), KeyModifiers::NONE));
        let search_id = match &app.modal {
            Modal::ProjectSearch { pending_at, searching, search_id, .. } => {
                assert!(pending_at.is_some());
                assert!(*searching);
                *search_id
            }
            _ => panic!("Modal::ProjectSearch attendue"),
        };
        // Simule l'arrivée du résultat après annulation du délai.
        if let Modal::ProjectSearch { ref mut pending_at, .. } = app.modal {
            *pending_at = None;
        }
        app.handle_files(FilesMsg::ProjectSearchDone {
            project: proj_path.clone(),
            id: search_id,
            query: "fn".into(),
            regex: true,
            result: SearchResult {
                matches: vec![SearchMatch {
                    path: "src/ui.rs".into(),
                    line: 17,
                    col: 5,
                    text: "    fn render()".into(),
                    ranges: vec![(4, 6)],
                }],
                truncated: false,
                cancelled: false,
                timed_out: false,
                error: None,
            },
        });
        app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        let viewer = app.projects[0].viewer.as_ref().expect("aperçu attendu");
        assert_eq!(viewer.rel_path, "src/ui.rs");
        assert_eq!(viewer.target_line, Some(17));

        // Échap positionne le drapeau d'annulation sur une recherche en cours.
        let flag = Arc::new(AtomicBool::new(false));
        app.open_project_search();
        if let Modal::ProjectSearch { ref mut cancel, .. } = app.modal {
            *cancel = Some(Arc::clone(&flag));
        }
        app.handle_key(key(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::None));
        assert!(flag.load(Ordering::Relaxed));
    }

    #[test]
    fn palette_lists_worktree_entries_after_prev_project() {
        let mut app = test_app_with_projects();
        // Projet normal : deux entrées worktree après « Projet : précédent », pas « supprimer ».
        let entries = app.palette_entries(PaletteKind::Commands);
        let prev_pos = entries.iter().position(|e| matches!(e.action, Action::PrevProject)).unwrap();
        assert_eq!(entries[prev_pos + 1].label, i18n::tr("Projet : nouveau worktree…"));
        assert!(matches!(entries[prev_pos + 1].action, Action::NewWorktree));
        assert_eq!(entries[prev_pos + 2].label, i18n::tr("Projet : ouvrir un worktree…"));
        assert!(matches!(entries[prev_pos + 2].action, Action::OpenWorktree));
        assert!(!entries.iter().any(|e| matches!(e.action, Action::RemoveWorktree)));

        // Projet worktree : « Projet : supprimer le worktree… » juste après.
        app.projects[0].worktree_of = Some(PathBuf::from("/tmp/main-repo"));
        let entries_wt = app.palette_entries(PaletteKind::Commands);
        let prev_pos = entries_wt.iter().position(|e| matches!(e.action, Action::PrevProject)).unwrap();
        assert_eq!(entries_wt[prev_pos + 1].label, i18n::tr("Projet : nouveau worktree…"));
        assert_eq!(entries_wt[prev_pos + 2].label, i18n::tr("Projet : ouvrir un worktree…"));
        assert_eq!(entries_wt[prev_pos + 3].label, i18n::tr("Projet : supprimer le worktree…"));
        assert!(matches!(entries_wt[prev_pos + 3].action, Action::RemoveWorktree));
    }

    #[test]
    fn add_worktree_project_inserts_after_main_and_existing_worktrees() {
        let mut app = test_app_with_projects();
        let main = app.projects[0].path.clone();
        let other = app.projects[1].path.clone();
        let wt1 = PathBuf::from("/tmp/sidetty-wt-a");
        let wt2 = PathBuf::from("/tmp/sidetty-wt-b");
        app.add_worktree_project(&wt1, Some(&main), None, false);
        app.add_worktree_project(&wt2, Some(&main), None, false);
        let paths: Vec<PathBuf> = app.projects.iter().map(|p| p.path.clone()).collect();
        assert_eq!(paths, vec![main.clone(), wt1, wt2, other]);
        assert_eq!(app.projects[1].worktree_of.as_ref(), Some(&main));
        assert_eq!(app.projects[2].worktree_of.as_ref(), Some(&main));
    }

    #[test]
    fn text_input_ignores_alt_chars_and_close_tab_preserves_active_and_preview() {
        // Alt+lettre ne doit pas insérer de caractère dans un champ texte.
        let mut input = TextInput::new("abc");
        assert!(!input.edit(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT)));
        assert_eq!(input.text, "abc");

        // Fermer un onglet Doc situé avant l'onglet actif garde le même onglet actif.
        let mut app = test_app_with_projects();
        let make_doc = |key: &str| Tab::Doc {
            key: key.into(),
            title: key.into(),
            subtitle: String::new(),
            lines: Vec::new(),
            scroll: 0,
            loading: false,
            diff: None,
        };
        app.projects[0].tabs = vec![make_doc("d0"), make_doc("d1"), make_doc("d2")];
        app.projects[0].active_tab = 1;
        app.close_tab(0, false);
        assert_eq!(app.projects[0].active_tab, 0);
        assert!(matches!(app.projects[0].tabs[0], Tab::Doc { ref key, .. } if key == "d1"));

        // Fermer l'onglet contenant `preview_editor` restaure l'aperçu et l'onglet précédent.
        let prev_viewer = ViewerState::new("README.md".into(), PathBuf::from("/tmp/README.md"), None);
        app.projects[0].tabs = vec![
            make_doc("diff"),
            Tab::Term { root: Node::Leaf(42), active: 42, zoomed: false, done: false, name: None },
        ];
        app.projects[0].active_tab = 1;
        app.projects[0].preview_editor = Some(42);
        app.projects[0].editor_pane = Some(42);
        app.projects[0].viewer_stash = Some(prev_viewer);
        app.projects[0].viewer_prev_tab = Some(0);
        app.close_tab(1, false);
        assert_eq!(app.projects[0].preview_editor, None);
        assert_eq!(app.projects[0].editor_pane, None);
        assert_eq!(app.projects[0].active_tab, 0);
        assert_eq!(app.projects[0].viewer.as_ref().map(|v| v.rel_path.as_str()), Some("README.md"));
    }

    #[test]
    fn paste_and_modals_handle_palette_branches_help_and_cancellation() {
        let mut app = test_app_with_projects();

        // Coller dans la palette filtre et remet la sélection à 0.
        app.open_palette(PaletteKind::Commands);
        if let Modal::Palette { ref mut selected, .. } = app.modal {
            *selected = 3;
        }
        app.handle_paste("  thème\n");
        match &app.modal {
            Modal::Palette { filter, selected, .. } => {
                assert_eq!(filter.text, "thème");
                assert_eq!(*selected, 0);
            }
            _ => panic!("la palette devrait rester ouverte"),
        }

        // Un clic dans la palette (hors entrée) ne la ferme pas ; un clic dehors la ferme.
        app.hit.modal_rect = Some(Rect::new(10, 5, 60, 20));
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 15,
            row: 6,
            modifiers: KeyModifiers::NONE,
        });
        assert!(matches!(app.modal, Modal::Palette { .. }));
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1,
            row: 1,
            modifiers: KeyModifiers::NONE,
        });
        assert!(matches!(app.modal, Modal::None));

        // Branches : coller nettoie les retours à la ligne et réinitialise `selected`,
        // et Ctrl+N vide / Ctrl+F sur la branche courante / Ctrl+D sur une distante gardent la modale ouverte.
        let mk_branch = |name: &str, current: bool, remote: bool| Branch {
            name: name.into(),
            current,
            remote,
            upstream: None,
            merged: false,
            date: 0,
            subject: String::new(),
            worktree_path: None,
        };
        app.set_modal(Modal::Branches {
            filter: TextInput::default(),
            list: vec![mk_branch("main", true, false), mk_branch("origin/dev", false, true)],
            selected: 1,
            loading: false,
        });
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert!(matches!(app.modal, Modal::Branches { .. }));
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert!(matches!(app.modal, Modal::Branches { .. }));
        app.handle_paste("main\n");
        match &app.modal {
            Modal::Branches { filter, selected, .. } => {
                assert_eq!(filter.text, "main");
                assert_eq!(*selected, 0);
            }
            _ => panic!("branches modal should remain open"),
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert!(matches!(app.modal, Modal::Branches { .. }));

        // Remplacer ProjectSearch par une autre modale annule la recherche en arrière-plan et nettoie `drag`.
        let flag = Arc::new(AtomicBool::new(false));
        app.open_project_search();
        if let Modal::ProjectSearch { ref mut cancel, .. } = app.modal {
            *cancel = Some(Arc::clone(&flag));
        }
        app.drag = Some(Drag::Sidebar);
        app.error("Erreur", "détail");
        assert!(flag.load(Ordering::Relaxed));
        assert!(app.drag.is_none());

        // Help défile au clavier et à la molette, et InputClosed quitte proprement.
        app.run_action(Action::Help);
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert!(matches!(app.modal, Modal::Help { scroll: 1 }));
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert!(matches!(app.modal, Modal::Help { scroll: 4 }));
        app.handle(AppEvent::InputClosed);
        assert!(app.quit);
    }

    #[test]
    fn wheel_moves_the_git_card_selection_one_line_per_notch() {
        let mut app = test_app_with_projects();
        let change = |i: usize| Change { path: format!("f{i}"), code: 'M', group: Group::Unstaged, orig_path: None };
        app.projects[0].status = Some(Status { unstaged: (0..6).map(change).collect(), ..Default::default() });
        app.hit.changes_area = Rect::new(0, 10, 30, 10);
        let wheel = |app: &mut App, kind| app.handle_mouse(MouseEvent { kind, column: 5, row: 12, modifiers: KeyModifiers::NONE });
        wheel(&mut app, MouseEventKind::ScrollDown);
        assert_eq!(app.sel_change, 1);
        wheel(&mut app, MouseEventKind::ScrollDown);
        assert_eq!(app.sel_change, 2);
        wheel(&mut app, MouseEventKind::ScrollUp);
        assert_eq!(app.sel_change, 1);
    }

    #[test]
    fn tab_drag_close_doc_and_async_pane_exit_keep_indices_consistent() {
        let mut app = test_app_with_projects();
        let make_term = |id: PaneId| Tab::Term { root: Node::Leaf(id), active: id, zoomed: false, done: false, name: None };
        let path = app.projects[0].path.clone();

        // Glisser un onglet met à jour `viewer_prev_tab`.
        app.projects[0].tabs = vec![dummy_doc_tab("d0"), dummy_doc_tab("d1"), dummy_doc_tab("d2")];
        app.projects[0].active_tab = 0;
        app.projects[0].viewer_prev_tab = Some(2);
        app.hit.tabs = vec![(0, Rect::new(0, 0, 10, 1)), (1, Rect::new(14, 0, 10, 1)), (2, Rect::new(28, 0, 10, 1))];
        app.drag = Some(Drag::Tab { index: 0, dragged: false, last_x: 2 });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 30,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.projects[0].active_tab, 2);
        assert_eq!(app.projects[0].viewer_prev_tab, Some(1));
        app.drag = None;

        // `close_doc_tab` décale `viewer_prev_tab`.
        app.projects[0].active_tab = 0;
        app.close_doc_tab();
        assert_eq!(app.projects[0].viewer_prev_tab, Some(0));

        // Fermeture asynchrone d'un panneau avant l'onglet en cours de renommage : l'indice suit.
        app.projects[0].tabs = vec![make_term(101), make_term(102), make_term(103)];
        app.pane_project.insert(101, path.clone());
        app.pane_project.insert(102, path.clone());
        app.pane_project.insert(103, path);
        app.projects[0].active_tab = 2;
        app.open_rename_tab(2);
        app.close_pane(101, false);
        assert!(matches!(app.modal, Modal::RenameTab { index: 1, .. }));
        // Si l'onglet en cours de renommage se ferme lui-même, la modale se ferme.
        app.close_pane(103, false);
        assert!(matches!(app.modal, Modal::None));
    }
}
