"""Fenêtre principale : barre latérale (projets + git) et terminaux du projet actif."""

import os
import platform
import time

from gi.repository import Adw, Gdk, Gio, GLib, Gtk

from . import agents as agent_mod
from .files import editor as editor_mod
from . import files as files_mod
from .text import links as links_mod
from .launch import nested
from .ui.dialogs import branch_menu, project_menu
from .launch import update as update_mod
from .git import worktree as worktree_mod
from .ui.sidebar.agents_panel import AgentsPanel
from .terminal.command_watch import ACTIVITY_QUIET_SECONDS, alert_allowed, alert_label, format_duration
from .config import CONFIG_DIR, DATA_DIR, safe_float, safe_int
from .config.edit import set_config_values
from .ui.sidebar.git_panel import GitPanel
from .git import GitError, Repo, display_ref
from .i18n import tr, tr_n
from .ui.dialogs.helix_dialog import HelixDownload
from .ui.tabs.md_view import PreviewPanel
from .ui.tabs.project_view import ProjectView
from .config import themes as theme_store
from .ui.logo import LogoArea
from .ui.dialogs.palette import CommandPalette
from .ui.sidebar.projects_panel import ProjectsPanel
from .ui.dialogs.quick_open import QuickOpenDialog
from .ui.dialogs.search_dialog import ProjectSearchDialog
from .ui.sidebar.sidebar_logic import normalize_collapsed_cards, serialize_collapsed_cards
from .ui.sidebar.sidebar_rail import SidebarRail
from .ui.tabs.terminal import Terminal, TerminalTab
from .util import format_date, run_async, safe_text, shorten_home

ZOOM_STEPS = [0.7, 0.8, 0.9, 1.0, 1.1, 1.2, 1.35, 1.5, 1.75, 2.0]
OTHER_PROJECTS_POLL_SECONDS = 30
EDITOR_ESC_DELAY_MS = 60
_HINT_MODIFIER_KEYVALS = {
    Gdk.KEY_Shift_L,
    Gdk.KEY_Shift_R,
    Gdk.KEY_Control_L,
    Gdk.KEY_Control_R,
    Gdk.KEY_Alt_L,
    Gdk.KEY_Alt_R,
    Gdk.KEY_Super_L,
    Gdk.KEY_Super_R,
    Gdk.KEY_Meta_L,
    Gdk.KEY_Meta_R,
    Gdk.KEY_Caps_Lock,
    Gdk.KEY_ISO_Level3_Shift,
}


class Project:
    def __init__(self, path):
        self.path = path
        self.name = os.path.basename(path.rstrip(os.sep)) or path
        self.repo = Repo(path)
        self.worktree_of = None
        # Branches locales (`LocalBranch`) d'un dépôt ouvert à sa racine, ou None.
        self.branches = None
        self.status = None
        self.activity = None  # None | running | done | bell
        self.last_output = 0.0
        self.last_alert = None
        self.draft = ""
        self.graph_key = None
        self.next_auto_refresh = 0.0
        self.agents = []
        self.last_active_agent = None
        self.active_agents = 0
        self.viewer_path = None
        self.viewer_scroll = 0.0
        self.editor_terminal = None
        # Éditeur ouvert à la place de l'aperçu, et l'aperçu qu'il remplace (chemin, défilement) :
        # il revient quand on quitte l'éditeur.
        self.preview_editor = None
        self.viewer_stash = None
        self.viewer_prev_page = None
        self.project_files = None
        self.project_files_inflight = False
        self._project_files_callbacks = []
        self._git_status_sig = None


def _git_status_sig(project):
    """Empreinte de l'état git du projet (invalide le cache d'ouverture rapide si elle change)."""
    st = project.status
    if not project.repo.is_repo or st is None:
        return (project.repo.is_repo, project.repo.root, None)
    return (
        True,
        project.repo.root,
        st.branch,
        st.oid,
        st.refs_sig,
        tuple((c.path, c.code, c.orig_path) for c in st.conflicts),
        tuple((c.path, c.code, c.orig_path) for c in st.staged),
        tuple((c.path, c.code, c.orig_path) for c in st.unstaged),
        tuple((c.path, c.code, c.orig_path) for c in st.untracked),
    )


class AgentsController:
    """Balaye les agents hors du fil GTK (1 s projet actif, 5 s tous les projets, nettoyage horaire)."""

    def __init__(self, window):
        self.window = window
        self._inflight = False
        self._tick_count = 0
        self._sources = []
        if window.settings.get("agents", True):
            self.start()

    def start(self):
        if self._sources:
            return
        self._tick_count = 0
        self._run_cleanup()
        self._sources = [
            GLib.timeout_add_seconds(1, self._tick),
            GLib.timeout_add_seconds(3600, self._run_cleanup),
        ]

    def stop(self):
        for source in self._sources:
            GLib.source_remove(source)
        self._sources.clear()

    def _run_cleanup(self):
        directory = agent_mod.agents_dir()
        retention = self.window.settings.get("agents_retention_days", 7)
        run_async(lambda: agent_mod.cleanup_agents(directory, retention))
        return True

    def _tick(self):
        self._tick_count += 1
        all_projects = self._tick_count == 1 or (self._tick_count % 5 == 0)
        self.scan(all_projects=all_projects)
        return True

    def scan(self, all_projects=False):
        if self._inflight or not self.window.settings.get("agents", True) or not self.window.projects:
            return
        if all_projects:
            paths = [p.path for p in self.window.projects]
        elif self.window.active is not None:
            paths = [self.window.active.path]
        else:
            return
        self._inflight = True
        claude_dir = agent_mod.claude_config_dir()
        generic_dir = agent_mod.agents_dir()

        everything = [p.path for p in self.window.projects]

        def work():
            return agent_mod.scan_all(claude_dir, generic_dir, paths, all_projects=everything)

        def done(result, error):
            self._inflight = False
            if self._sources and error is None and result is not None:
                self.window.on_agents_scanned(result)

        run_async(work, done)


class GitController:
    """Rafraîchit l'état git des projets sans jamais bloquer l'interface.

    Déclencheurs : modifications dans .git (index, HEAD, refs), activité dans un
    terminal du projet (Claude qui édite des fichiers, une commande git…), et un
    sondage léger tant que la fenêtre a le focus.
    """

    def __init__(self, window):
        self.window = window
        self.timers = {}
        self.inflight = set()
        self.again = set()
        self.monitors = []
        interval = max(1, int(window.settings.get("poll_interval") or 3))
        self._sources = [
            GLib.timeout_add_seconds(interval, self._poll_active),
            GLib.timeout_add_seconds(OTHER_PROJECTS_POLL_SECONDS, self._poll_others),
        ]

    def stop(self):
        self.watch(None)
        for source in self._sources:
            GLib.source_remove(source)
        self._sources.clear()
        for _, source in self.timers.values():
            GLib.source_remove(source)
        self.timers.clear()
        self.again.clear()

    def request(self, project, delay_ms=150, auto=False):
        """Demande un rafraîchissement. `auto` (sondage, activité, fichiers) respecte
        un délai minimal proportionnel au coût du dernier `git status` du projet."""
        if not self._sources or project is None or project not in self.window.projects:
            return
        now = time.monotonic()
        due = now + max(0, delay_ms) / 1000
        if auto:
            due = max(due, project.next_auto_refresh)
        previous = self.timers.get(project)
        if previous is not None:
            if previous[0] <= due:
                return
            GLib.source_remove(previous[1])
        self.timers[project] = (due, GLib.timeout_add(round((due - now) * 1000), self._fire, project))

    def _fire(self, project):
        self.timers.pop(project, None)
        if project not in self.window.projects:
            return False
        if project in self.inflight:
            self.again.add(project)
            return False
        self.inflight.add(project)
        repo = project.repo
        was_repo = repo.is_repo

        found = {}

        def work():
            if not repo.is_repo:
                repo.discover()
            if not repo.is_repo:
                return None
            try:
                status = repo.status()
            except Exception:
                # Dossier supprimé, dépôt cassé… : on réévalue la découverte dans le thread.
                repo.discover()
                raise
            # Dépôt principal ouvert à sa racine : ses worktrees, même créés hors de sidetty, et
            # ses branches locales.
            if repo.worktree_of is None and os.path.realpath(project.path) == os.path.realpath(repo.root):
                found["worktrees"] = worktree_mod.linked_worktrees(repo.root, repo.git_dir)
                try:
                    found["branches"] = repo.local_branches()
                except GitError:
                    found["branches"] = None
            return status

        started = time.monotonic()

        def done(status, error):
            self.inflight.discard(project)
            if not self._sources or project not in self.window.projects:
                self.again.discard(project)
                return
            cost = time.monotonic() - started
            # Dépôt lent (des dizaines de milliers de fichiers) : on espace les sondages.
            project.next_auto_refresh = time.monotonic() + min(30.0, cost * 6)
            prev_wt = project.worktree_of
            project.worktree_of = repo.worktree_of
            project.status = status
            new_sig = _git_status_sig(project)
            if project._git_status_sig != new_sig:
                project.project_files = None
                project._git_status_sig = new_sig
            branches = found.get("branches") if status is not None else None
            if project.worktree_of != prev_wt or branches != project.branches:
                project.branches = branches
                self.window.projects_panel.refresh_all()
            self.window.on_status(project)
            if found.get("worktrees") is not None:
                self.window.sync_discovered_worktrees(project, found["worktrees"])
            if repo.is_repo and not was_repo and project is self.window.active:
                self.watch(project)
            if project in self.again:
                self.again.discard(project)
                self.request(project, 100)

        run_async(work, done)
        return False

    def watch(self, project):
        for monitor in self.monitors:
            monitor.cancel()
        self.monitors = []
        if project is None:
            return
        git_dir = project.repo.git_dir
        if not git_dir:
            return
        for sub in ("", "refs/heads"):
            directory = Gio.File.new_for_path(os.path.join(git_dir, sub))
            try:
                monitor = directory.monitor_directory(Gio.FileMonitorFlags.WATCH_MOVES, None)
            except GLib.Error:
                continue
            monitor.connect("changed", lambda *_args, p=project: self.request(p, 300, auto=True))
            self.monitors.append(monitor)

    def _poll_active(self):
        window = self.window
        if window.is_active() and window.active is not None:
            self.request(window.active, 0, auto=True)
        return True

    def _poll_others(self):
        window = self.window
        if window.is_active():
            for project in window.projects:
                if project is not window.active:
                    self.request(project, 0, auto=True)
        return True


class SidettyWindow(Adw.ApplicationWindow):
    __gtype_name__ = "SidettyWindow"

    def __init__(self, app):
        super().__init__(application=app, title="Sidetty")
        self.app = app
        self.settings = app.settings
        self.state = app.state
        self.projects = []
        self.views = {}
        self.active = None
        self.zoom = safe_float(self.state.get("zoom", 1.0), 1.0, min_value=0.5, max_value=3.0)
        self.themes = theme_store.load()
        raw_theme = self.state.get("terminal_theme", "system")
        self.theme_id = raw_theme if isinstance(raw_theme, str) and (raw_theme == "system" or raw_theme in self.themes) else "system"
        self._closing = False
        self._agent_stop_requests = {}  # clé d'agent -> instant monotonic du dernier SIGTERM
        self._sidebar_collapsed = bool(self.state.get("sidebar_collapsed", False))
        self._expanded_sidebar_width = safe_int(self.state.get("sidebar_width", 340), 340, min_value=250, max_value=16384)
        self._collapsed_cards = normalize_collapsed_cards(self.state.get("collapsed_cards", []))
        self._syncing_sidebar = False
        self._syncing_paned = False
        self._pane_mode = None
        self._restored_projects = set()
        self._pending_prefill = {}
        self._project_popover = None
        # Téléchargement de Helix en cours (`HelixDownload`, avec sa fenêtre de progression).
        self._helix_download = None
        # Diffs côte à côte quand la place le permet (réglage `diff_side_by_side`, touche `v`).
        self.diff_split = bool(self.settings.get("diff_side_by_side", True))
        # Fichier à ouvrir dès que Helix est prêt, avec la largeur de l'aperçu si l'éditeur
        # doit prendre sa place.
        self._pending_editor_target = None
        self._hints = None
        # Nouvelle version publiée : (version, url), ou None.
        self._update_release = None
        self._update_checking = False

        width, height = 1300, 820
        raw_size = self.state.get("window_size", [1300, 820])
        if isinstance(raw_size, (list, tuple)) and len(raw_size) == 2:
            w = safe_int(raw_size[0], 0, max_value=16384)
            h = safe_int(raw_size[1], 0, max_value=16384)
            if w > 0 and h > 0:
                width, height = w, h
        self.set_default_size(width, height)
        if self.state.get("maximized"):
            self.maximize()
        self.set_icon_name(app.get_application_id())

        self._build_ui()
        self._install_actions()
        window_keys = Gtk.EventControllerKey()
        window_keys.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        window_keys.connect("key-pressed", self._on_window_key_pressed)
        self.add_controller(window_keys)
        self.apply_color_scheme()
        self.git_ctl = GitController(self)
        self.agents_ctl = AgentsController(self)
        self.connect("close-request", self._on_close_request)
        self.connect("notify::is-active", self._on_active_changed)
        self._theme_handler = Adw.StyleManager.get_default().connect("notify::dark", self._on_theme_changed)
        self._sources = [GLib.timeout_add_seconds(1, self._tick_activity)]
        if self.settings.get("check_updates", True):
            GLib.idle_add(lambda: (self._check_updates(), False)[1])
            self._sources.append(GLib.timeout_add_seconds(update_mod.CHECK_INTERVAL, lambda: (self._check_updates(), True)[1]))

        raw_projects = self.state.get("projects", [])
        if isinstance(raw_projects, list):
            for path in raw_projects:
                if isinstance(path, str) and os.path.isdir(path):
                    self.add_project(path, activate=False, save=False)
        last = self.state.get("active_project")
        target = next((p for p in self.projects if p.path == last), None) or (self.projects[0] if self.projects else None)
        if not self.projects:
            cwd = os.getcwd()
            if os.path.isdir(cwd) and cwd != os.path.expanduser("~"):
                target = self.add_project(cwd, activate=False)
        if target is not None:
            self.activate_project(target)
        else:
            self.main_stack.set_visible_child_name("__welcome__")
            self.git_panel.set_project(None)
            self.sidebar_rail.refresh()

    # -- interface ----------------------------------------------------------- #

    def _build_ui(self):
        header = Adw.HeaderBar()
        self.sidebar_button = Gtk.ToggleButton(
            icon_name="sidebar-show-symbolic",
            active=not self._sidebar_collapsed,
            tooltip_text=tr("Barre latérale (Alt+Maj+B)"),
        )
        self.sidebar_button.connect("toggled", self._on_sidebar_button_toggled)
        header.pack_start(self.sidebar_button)
        self.title_widget = Adw.WindowTitle(title="Sidetty", subtitle="")
        header.set_title_widget(self.title_widget)

        menu = Gio.Menu()
        terminals = Gio.Menu()
        terminals.append(tr("Nouveau terminal"), "win.new-tab")
        terminals.append(tr("Diviser à droite"), "win.split-right")
        terminals.append(tr("Diviser en bas"), "win.split-down")
        menu.append_section(None, terminals)
        projects = Gio.Menu()
        projects.append(tr("Ajouter un projet…"), "win.add-project")
        projects.append(tr("Ouvrir le dossier du projet"), "win.open-folder")
        menu.append_section(None, projects)
        theme_menu = Gio.Menu()
        theme_menu.append(tr("Système (Adwaita clair ou sombre)"), "win.theme::system")
        for theme_id, theme in self.themes.items():
            theme_menu.append(theme.get("name", theme_id), f"win.theme::{theme_id}")
        view = Gio.Menu()
        view.append(tr("Commandes…"), "win.palette")
        view.append_submenu(tr("Thème du terminal"), theme_menu)
        view.append(tr("Assistant de configuration…"), "win.setup-assistant")
        menu.append_section(None, view)
        zoom = Gio.Menu()
        zoom.append(tr("Agrandir le texte"), "win.zoom-in")
        zoom.append(tr("Réduire le texte"), "win.zoom-out")
        zoom.append(tr("Taille normale"), "win.zoom-reset")
        menu.append_section(None, zoom)
        about = Gio.Menu()
        about.append(tr("Raccourcis clavier"), "win.shortcuts")
        about.append(tr("À propos de Sidetty"), "win.about")
        menu.append_section(None, about)
        menu_button = Gtk.MenuButton(icon_name="open-menu-symbolic", menu_model=menu, primary=True, tooltip_text=tr("Menu"))
        header.pack_end(menu_button)
        header.pack_end(Gtk.Button(label=tr("Commandes"), action_name="win.palette", tooltip_text=tr("Commandes (Ctrl+Espace ou Alt+Maj+X)")))
        for icon, action, tip in (
            ("system-search-symbolic", "win.search-project", tr("Rechercher dans le projet (Alt+Maj+M)")),
            ("sidetty-split-down-symbolic", "win.split-down", tr("Diviser en bas (Alt+Maj+E)")),
            ("sidetty-split-right-symbolic", "win.split-right", tr("Diviser à droite (Alt+Maj+D)")),
            ("tab-new-symbolic", "win.new-tab", tr("Nouveau terminal (Alt+Maj+T)")),
        ):
            header.pack_end(Gtk.Button(icon_name=icon, action_name=action, tooltip_text=tip))

        self.sidebar = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        self.sidebar.set_size_request(250, -1)
        self.projects_panel = ProjectsPanel(self)
        self.agents_panel = AgentsPanel(self)
        self.git_panel = GitPanel(self)
        self.sidebar.append(self.projects_panel)
        lower = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        lower.append(self.agents_panel)
        agents_sep = Gtk.Separator()
        lower.append(agents_sep)
        self.agents_panel.bind_separator(agents_sep)
        lower.append(self.git_panel)
        self.projects_panel.split.set_end_child(lower)

        self.sidebar_rail = SidebarRail(self)
        self.sidebar_stack = Gtk.Stack(hhomogeneous=False, vhomogeneous=False)
        self.sidebar_stack.add_css_class("sidetty-sidebar")
        self.sidebar_stack.add_named(self.sidebar, "full")
        self.sidebar_stack.add_named(self.sidebar_rail, "rail")

        welcome = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14, valign=Gtk.Align.CENTER)
        welcome.append(LogoArea(size=84))
        tagline = Gtk.Label(label=tr("Le terminal au centre, git à côté."))
        tagline.add_css_class("title-3")
        hint = Gtk.Label(label=tr("Ajoute un dossier de projet : ses terminaux s'ouvrent ici, son arbre git à gauche."))
        hint.add_css_class("dim-label")
        button = Gtk.Button(label=tr("Ajouter un projet…"), halign=Gtk.Align.CENTER, action_name="win.add-project")
        button.add_css_class("pill")
        button.add_css_class("suggested-action")
        for widget in (tagline, hint, button):
            welcome.append(widget)
        self.main_stack = Gtk.Stack(hexpand=True, vexpand=True)
        self.main_stack.set_size_request(240, -1)
        self.main_stack.add_named(welcome, "__welcome__")

        self.preview_panel = PreviewPanel(self)
        parsed_vw = safe_int(self.state.get("viewer_width"), 0, max_value=16384)
        self._viewer_width = parsed_vw if parsed_vw >= 240 else None
        self.workspace_paned = Gtk.Paned(orientation=Gtk.Orientation.HORIZONTAL, hexpand=True, vexpand=True)
        self.workspace_paned.set_start_child(self.main_stack)
        self.workspace_paned.set_end_child(self.preview_panel)
        self.workspace_paned.set_resize_start_child(True)
        self.workspace_paned.set_resize_end_child(False)
        self.workspace_paned.set_shrink_start_child(False)
        self.workspace_paned.set_shrink_end_child(False)

        self.paned = Gtk.Paned(orientation=Gtk.Orientation.HORIZONTAL)
        self.paned.set_start_child(self.sidebar_stack)
        self.paned.set_end_child(self.workspace_paned)
        self.paned.set_resize_start_child(False)
        self.paned.set_shrink_start_child(False)
        self.paned.set_shrink_end_child(False)
        self.paned.connect("notify::position", self._on_paned_position)
        self._apply_sidebar_mode(save=False)
        self._apply_collapsed_cards()

        self.toast_overlay = Adw.ToastOverlay()
        overlay = Gtk.Overlay()
        overlay.set_child(self.paned)
        self.update_popup = self._build_update_popup()
        overlay.add_overlay(self.update_popup)
        self.toast_overlay.set_child(overlay)
        toolbar = Adw.ToolbarView()
        toolbar.add_top_bar(header)
        toolbar.set_content(self.toast_overlay)
        self.set_content(toolbar)

    def _install_actions(self):
        H, V = Gtk.Orientation.HORIZONTAL, Gtk.Orientation.VERTICAL
        for name, callback in (
            ("new-tab", lambda: self._with_view(lambda v: v.new_tab())),
            ("split-right", lambda: self._with_view(lambda v: v.split(H))),
            ("split-down", lambda: self._with_view(lambda v: v.split(V))),
            ("close-pane", lambda: self._with_view(lambda v: v.close_current_pane())),
            ("add-project", self.choose_project),
            ("open-folder", self._open_folder),
            ("toggle-sidebar", lambda: self.set_sidebar_collapsed(not self._sidebar_collapsed)),
            ("focus-commit", self._focus_commit),
            ("refresh-git", self._refresh_all),
            ("zoom-in", lambda: self._zoom(1)),
            ("zoom-out", lambda: self._zoom(-1)),
            ("zoom-reset", lambda: self._zoom(0)),
            ("next-project", lambda: self._cycle_project(1)),
            ("prev-project", lambda: self._cycle_project(-1)),
            ("new-worktree", self.show_new_worktree),
            ("open-worktree", self.show_open_worktree),
            ("remove-worktree", self.ask_remove_worktree),
            ("remove-project", lambda: self.active is not None and self.remove_project(self.active)),
            ("focus-left", lambda: self._focus_direction(-1, 0)),
            ("focus-right", lambda: self._focus_direction(1, 0)),
            ("focus-up", lambda: self._focus_direction(0, -1)),
            ("focus-down", lambda: self._focus_direction(0, 1)),
            ("shortcuts", self._show_shortcuts),
            ("about", self._show_about),
            ("palette", self.show_palette),
            ("theme-menu", self.show_theme_palette),
            ("setup-assistant", self.show_setup_assistant),
            ("zoom-pane", lambda: self._with_view(lambda v: v.toggle_zoom())),
            ("equalize", lambda: self._with_view(lambda v: v.equalize())),
            ("next-tab", lambda: self._with_view(lambda v: v.tab_view.select_next_page())),
            ("prev-tab", lambda: self._with_view(lambda v: v.tab_view.select_previous_page())),
            ("agents", self._focus_agents),
            ("git-panel", self._focus_git_panel),
            ("git-changes", lambda: self._focus_git_tab("changes")),
            ("files-tree", lambda: self._focus_git_tab("files")),
            ("files-markdown", lambda: self._focus_git_tab("markdown")),
            ("quick-open", self.show_quick_open),
            ("search-project", self.show_project_search),
            ("close-viewer", self._close_preview),
            ("editor-open-viewed", self.open_viewer_in_editor),
            ("editor-open-project", self.open_project_in_editor),
            ("install-helix", self.open_helix_install),
            ("sidebar-wider", lambda: self._adjust_sidebar(40)),
            ("sidebar-narrower", lambda: self._adjust_sidebar(-40)),
            ("projects-bigger", lambda: self._adjust_projects(60)),
            ("projects-smaller", lambda: self._adjust_projects(-60)),
            ("projects-auto", lambda: self._adjust_projects(0)),
            ("graph-bigger", lambda: self._adjust_graph(60)),
            ("graph-smaller", lambda: self._adjust_graph(-60)),
            ("search-terminal", lambda: self._with_view(lambda v: v.open_search())),
            ("rename-tab", lambda: self._with_view(lambda v: v.rename_current_tab())),
            ("move-tab-left", lambda: self._with_view(lambda v: v.move_current_tab(-1))),
            ("move-tab-right", lambda: self._with_view(lambda v: v.move_current_tab(1))),
            ("move-pane-mode", lambda: self._enter_pane_mode("move")),
            ("resize-pane-mode", lambda: self._enter_pane_mode("resize")),
            ("terminal-hints", self.start_hints),
        ):
            action = Gio.SimpleAction.new(name, None)
            action.connect("activate", lambda _a, _p, cb=callback: cb())
            self.add_action(action)
        theme_action = Gio.SimpleAction.new_stateful("theme", GLib.VariantType.new("s"), GLib.Variant("s", self.theme_id))
        theme_action.connect("activate", lambda _a, param: self.set_theme(param.get_string()))
        self.add_action(theme_action)

    # -- projets ------------------------------------------------------------- #

    def add_project(self, path, activate=True, save=True):
        path = os.path.realpath(path)
        project = next((p for p in self.projects if p.path == path), None)
        if project is None:
            project = Project(path)
            self.projects.append(project)
            self.projects_panel.add(project)
            self.git_ctl.request(project, 50)
            self.sidebar_rail.refresh()
        if activate:
            self.activate_project(project)
        if save:
            self.save_state()
        return project

    def add_worktree_project(self, path, main_repo=None, prefill=None, activate=True, save=True):
        path = os.path.realpath(path)
        main_canon = os.path.realpath(main_repo) if main_repo else None
        project = next((p for p in self.projects if p.path == path), None)
        newly_added = project is None
        if project is None:
            pairs = [(p.path, p.worktree_of) for p in self.projects]
            insert_at = worktree_mod.insert_index(pairs, main_canon) if main_canon else len(self.projects)
            project = Project(path)
            project.worktree_of = main_canon
            self.projects.insert(insert_at, project)
            self.projects_panel.add(project, index=insert_at)
            self.git_ctl.request(project, 50)
            self.sidebar_rail.refresh()
        elif project.worktree_of is None and main_canon:
            project.worktree_of = main_canon
            self.projects_panel.refresh_all()
        if newly_added and prefill:
            self._pending_prefill[path] = prefill
        if activate:
            # Ouvert explicitement : il peut de nouveau être affiché automatiquement.
            hidden = self._hidden_worktrees()
            if path in hidden:
                self.state.set("hidden_worktrees", [p for p in hidden if p != path])
            self.activate_project(project)
        if save:
            self.save_state()
        return project

    def expanded_worktrees(self):
        """Dépôts dont la ligne « worktrees (n) » est dépliée dans la liste des projets."""
        raw = self.state.get("expanded_worktrees")
        return [p for p in raw if isinstance(p, str)] if isinstance(raw, list) else []

    def toggle_worktree_group(self, main):
        expanded = self.expanded_worktrees()
        if main in expanded:
            expanded.remove(main)
        else:
            expanded.append(main)
        self.state.set("expanded_worktrees", expanded)
        self.projects_panel.refresh_all()
        if self.active is not None:
            row = self.projects_panel.rows.get(self.active.path)
            if row is not None and row.get_visible():
                self.projects_panel.list.select_row(row)
        self.save_state()

    def expanded_branches(self):
        """Dépôts dont la ligne « branches (n) » est dépliée dans la liste des projets."""
        raw = self.state.get("expanded_branches")
        return [p for p in raw if isinstance(p, str)] if isinstance(raw, list) else []

    def toggle_branch_group(self, main):
        expanded = self.expanded_branches()
        if main in expanded:
            expanded.remove(main)
        else:
            expanded.append(main)
        self.state.set("expanded_branches", expanded)
        self.projects_panel.refresh_all()
        group = self.projects_panel.branch_groups.get(main)
        if group is not None:
            self.projects_panel.list.select_row(group)
        self.save_state()

    def project_branches(self):
        """Branches à afficher sous chaque dépôt : `{chemin du dépôt: [LocalBranch, …]}`."""
        return {p.path: p.branches for p in self.projects if p.branches is not None and p.worktree_of is None}

    def _branch_target(self, main, name):
        """Le projet du dépôt `main` et sa branche locale `name`, s'ils existent encore."""
        project = next((p for p in self.projects if p.path == main), None)
        if project is None or not project.branches:
            return None, None
        return project, next((b for b in project.branches if b.name == name), None)

    def run_branch_action(self, main, name, action=None):
        """Action d'une ligne de branche ; sans `action`, celle d'un clic (la première du menu) :
        ouvrir le dépôt, ouvrir le worktree de la branche, ou en créer un. Jamais une bascule."""
        project, branch = self._branch_target(main, name)
        if branch is None:
            return
        ids = branch_menu.entry_ids(branch.current, branch.worktree_path is not None)
        action = action or ids[0]
        if action not in ids:
            return
        if action == "open-project":
            self.activate_project(project)
        elif action == "open-worktree":
            self.open_or_activate_worktree(branch.worktree_path)
        elif action == "new-worktree":
            self.activate_project(project)
            self.show_new_worktree(initial_branch=branch.name)
        elif action == "switch":
            self.switch_project_branch(project, branch.name)

    def show_branch_menu(self, main, name, widget, x, y):
        """Menu d'une ligne de branche (clic droit, Maj+F10 ou touche Menu)."""
        _project, branch = self._branch_target(main, name)
        if branch is None:
            return
        menu = Gio.Menu()
        group = Gio.SimpleActionGroup()
        for entry in branch_menu.entry_ids(branch.current, branch.worktree_path is not None):
            action = Gio.SimpleAction.new(entry, None)
            action.connect("activate", lambda _a, _p, e=entry: self.run_branch_action(main, name, e))
            group.add_action(action)
            label = branch_menu.LABELS[entry]  # marqué par N_
            menu.append(tr(label), f"branch.{entry}")
        widget.insert_action_group("branch", group)
        if self._project_popover is not None:
            self._project_popover.unparent()
        popover = Gtk.PopoverMenu.new_from_model(menu)
        popover.set_has_arrow(False)
        popover.set_parent(widget)
        rect = Gdk.Rectangle()
        rect.x, rect.y, rect.width, rect.height = int(x), int(y), 1, 1
        popover.set_pointing_to(rect)

        def on_closed(pop):
            def drop():
                if self._project_popover is pop:
                    pop.unparent()
                    self._project_popover = None
                return False

            GLib.idle_add(drop)

        popover.connect("closed", on_closed)
        self._project_popover = popover
        popover.popup()

    def switch_project_branch(self, project, name, remote=False, create=False):
        """Bascule le dossier de `project` sur la branche `name` (distante si `remote`, nouvelle si
        `create`). Si un programme tourne dans un terminal de ce dossier de travail (ce projet ou un
        autre ouvert dans le même dépôt) ou qu'un agent y travaille, demande d'abord : ses fichiers
        changeraient sous lui et ses prochains commits iraient sur l'autre branche ; un worktree
        ouvre la branche dans un autre dossier sans rien déranger."""
        same_tree = self._projects_on_same_worktree(project)
        running = sorted({n for p in same_tree if p.path in self.views for n in self.views[p.path].running_processes()})
        agents = len({a.key for p in same_tree for a in getattr(p, "agents", []) or [] if a.is_active})
        repo = project.repo
        shown = display_ref(name)

        def switch():
            if create:
                self.git_panel.run_git(
                    tr("Créer la branche {name}", name=shown),
                    lambda: repo.create_branch(name),
                    success=tr("Branche « {name} » créée", name=shown),
                    project=project,
                )
                return
            func = (lambda: repo.switch_remote(name)) if remote else (lambda: repo.switch(name))
            self.git_panel.run_git(tr("Basculer sur {name}", name=shown), func, project=project)

        if not running and not agents:
            switch()
            return
        what = [safe_text(n) for n in running]
        if agents:
            what.append(tr_n("{n} agent en cours", "{n} agents en cours", agents))
        if create:
            body = tr(
                "Ce dossier est en cours d'utilisation : {what}. La nouvelle branche part de la branche "
                "courante, mais les prochains commits de ces programmes iraient sur elle. Un worktree crée "
                "la branche dans un autre dossier sans rien déranger.",
                what=", ".join(what),
            )
        else:
            body = tr(
                "Ce dossier est en cours d'utilisation : {what}. Changer de branche remplace ses fichiers "
                "pendant que ces programmes travaillent, et leurs prochains commits iraient sur cette "
                "branche. Un worktree ouvre la branche dans un autre dossier sans rien déranger.",
                what=", ".join(what),
            )
        dialog = Adw.AlertDialog(
            heading=tr("Basculer {folder} sur {branch} ?", folder=safe_text(project.name), branch=shown),
            body=body,
        )
        dialog.add_response("cancel", tr("Annuler"))
        dialog.add_response("worktree", tr("Ouvrir dans un worktree"))
        dialog.add_response("switch", tr("Basculer quand même"))
        dialog.set_response_appearance("worktree", Adw.ResponseAppearance.SUGGESTED)
        dialog.set_response_appearance("switch", Adw.ResponseAppearance.DESTRUCTIVE)
        dialog.set_default_response("worktree")
        dialog.set_close_response("cancel")

        def on_response(_dialog, response):
            if response == "switch":
                switch()
            elif response == "worktree" and project in self.projects:
                self.activate_project(project)
                self.show_new_worktree(initial_branch=name)

        dialog.connect("response", on_response)
        dialog.present(self)

    def _projects_on_same_worktree(self, project):
        """Projets ouverts dans le même dossier de travail que `project` (lui compris) : la racine du
        dépôt et ses sous-dossiers, pas ses worktrees, qui ont leurs propres fichiers."""
        root = project.repo.root
        if not root:
            return [project]
        root = os.path.realpath(root)
        return [p for p in self.projects if p is project or (p.repo.root and os.path.realpath(p.repo.root) == root)]

    def _hidden_worktrees(self):
        """Worktrees retirés de la liste par l'utilisateur : plus ajoutés automatiquement."""
        raw = self.state.get("hidden_worktrees")
        return [p for p in raw if isinstance(p, str)] if isinstance(raw, list) else []

    def sync_discovered_worktrees(self, main_project, found):
        """Affiche sous `main_project` les worktrees créés hors de sidetty, et retire ceux qui ont
        disparu, s'ils n'ont aucun terminal ouvert et ne sont pas le projet actif."""
        if main_project not in self.projects:
            return
        hidden = [p for p in self._hidden_worktrees() if os.path.exists(p)]
        if hidden != self._hidden_worktrees():
            self.state.set("hidden_worktrees", hidden)
        pairs = [(p.path, p.worktree_of) for p in self.projects]
        add, gone = worktree_mod.sync_worktrees(main_project.path, found, pairs, hidden)
        for path in add:
            self.add_worktree_project(path, main_repo=main_project.path, activate=False, save=False)
        for path in gone:
            project = next((p for p in self.projects if p.path == path), None)
            if project is None or project is self.active:
                continue
            view = self.views.get(path)
            if view is not None and view.terminals():
                continue
            self._do_remove_project(project)
        if add:
            self.save_state()

    def open_or_activate_worktree(self, wt_path):
        path = os.path.realpath(wt_path)
        existing = next((p for p in self.projects if p.path == path), None)
        if existing is not None:
            self.set_sidebar_collapsed(False)
            self.activate_project(existing)
            return
        if not os.path.isdir(path):
            self.toast(tr("Ce dossier n'existe pas"))
            return
        main_repo = None
        if self.active is not None:
            if self.active.worktree_of:
                main_repo = self.active.worktree_of
            elif self.active.repo.is_repo:
                main_repo = os.path.realpath(self.active.repo.root)
        if main_repo == path:
            main_repo = None
        self.set_sidebar_collapsed(False)
        self.add_worktree_project(path, main_repo=main_repo, prefill=None, activate=True)

    def activate_project(self, project):
        if self.active is project:
            self.projects_panel.select(project)
            return
        self._exit_pane_mode()
        self.cancel_hints()
        if self.active is not None and self.active.path in self.views:
            self.views[self.active.path].set_active(False)
        previous = self.active
        self.active = project
        view = self.views.get(project.path)
        if view is None:
            view = ProjectView(self, project)
            self.views[project.path] = view
            self.main_stack.add_named(view, project.path)
            restored = False
            if project.path not in self._restored_projects:
                self._restored_projects.add(project.path)
                if self.settings.get("restore_session", True):
                    sessions = self.state.get("sessions")
                    if isinstance(sessions, dict):
                        restored = view.restore_session(sessions.get(project.path))
            if not restored:
                prefill = self._pending_prefill.pop(project.path, None)
                view.new_tab(view.project_dir(), save=False, initial_input=prefill)
            else:
                self._pending_prefill.pop(project.path, None)
        view.set_active(True)
        self.main_stack.set_visible_child(view)
        project.activity = None
        if self.is_active():
            self._withdraw_alert(project)
        if previous is not None:
            self.projects_panel.update(previous)
        self.projects_panel.update(project)
        self.projects_panel.select(project)
        self.agents_panel.update(project)
        self.git_panel.set_project(project)
        self.preview_panel.set_project(project)
        self.sidebar_rail.refresh()
        self._update_title()
        self.git_ctl.watch(project)
        self.git_ctl.request(project, 0)
        self.agents_ctl.scan(all_projects=False)
        GLib.idle_add(view.focus_current)
        self.save_state()

    def _do_remove_project(self, project):
        if project not in self.projects:
            return
        self._withdraw_alert(project)
        view = self.views.get(project.path)
        if self.active is project:
            self._exit_pane_mode()
        timer = self.git_ctl.timers.pop(project, None)
        if timer is not None:
            GLib.source_remove(timer[1])
        self.git_ctl.again.discard(project)
        if view is not None:
            view.terminate_all()
            self.main_stack.remove(view)
            del self.views[project.path]
        self._restored_projects.discard(project.path)
        self._pending_prefill.pop(project.path, None)
        sessions = self.state.get("sessions")
        if isinstance(sessions, dict):
            sessions.pop(project.path, None)
        index = self.projects.index(project)
        self.projects.remove(project)
        self.projects_panel.remove(project)
        if self.active is project:
            self.active = None
            if self.projects:
                self.activate_project(self.projects[min(index, len(self.projects) - 1)])
            else:
                self.git_ctl.watch(None)
                self.main_stack.set_visible_child_name("__welcome__")
                self.agents_panel.update(None)
                self.git_panel.set_project(None)
                self.preview_panel.set_project(None)
                self._update_title()
        self.sidebar_rail.refresh()
        self.save_state()

    def show_project_menu(self, project, widget, x, y):
        """Menu d'un projet (clic droit sur la liste) : active ce projet, puis propose ses actions
        courantes ; GTK affiche à droite le raccourci des actions qui en ont un."""
        self.activate_project(project)
        menu = Gio.Menu()
        # Dépôt pas encore lu : on propose quand même le worktree (l'action dira ce qu'il en est).
        is_git = project.repo.is_repo or not project.repo.discovered
        for group in project_menu.sections(is_git, project.worktree_of is not None):
            section = Gio.Menu()
            for label, action in group:
                section.append(tr(label), action)
            menu.append_section(None, section)
        if self._project_popover is not None:
            self._project_popover.unparent()
        popover = Gtk.PopoverMenu.new_from_model(menu)
        popover.set_has_arrow(False)
        popover.set_parent(widget)
        rect = Gdk.Rectangle()
        rect.x, rect.y, rect.width, rect.height = int(x), int(y), 1, 1
        popover.set_pointing_to(rect)

        def on_closed(pop):
            def drop():
                if self._project_popover is pop:
                    pop.unparent()
                    self._project_popover = None
                return False

            GLib.idle_add(drop)

        popover.connect("closed", on_closed)
        self._project_popover = popover
        popover.popup()

    def remove_project(self, project):
        view = self.views.get(project.path)
        running = view.running_processes() if view else []

        def remove():
            # Un worktree retiré à la main n'est plus réaffiché automatiquement.
            if project.worktree_of is not None and os.path.exists(project.path):
                hidden = self._hidden_worktrees()
                if project.path not in hidden:
                    self.state.set("hidden_worktrees", hidden + [project.path])
            self._do_remove_project(project)

        if running:
            self.confirm(
                tr("Retirer « {name} » ?", name=project.name),
                tr("Ses terminaux seront fermés. Toujours en cours : {list}.", list=", ".join(sorted(set(running)))),
                tr("Retirer"),
                remove,
            )
        else:
            remove()

    def choose_project(self):
        dialog = Gtk.FileDialog(title=tr("Choisir le dossier d'un projet"), modal=True)
        if self.active is not None:
            dialog.set_initial_folder(Gio.File.new_for_path(os.path.dirname(self.active.path)))

        def done(dlg, result):
            try:
                folder = dlg.select_folder_finish(result)
            except GLib.Error:
                return
            if folder is not None and folder.get_path():
                self.add_project(folder.get_path())

        dialog.select_folder(self, None, done)

    def _cycle_project(self, step):
        if not self.projects:
            return
        index = self.projects.index(self.active) if self.active in self.projects else 0
        self.activate_project(self.projects[(index + step) % len(self.projects)])

    def is_project_visible(self, project):
        return project is self.active and self.is_active()

    # -- état git ------------------------------------------------------------ #

    def on_status(self, project):
        self.projects_panel.update(project)
        if project is self.active:
            self.git_panel.update_status()
            self._update_title()
        self.sidebar_rail.refresh()

    def on_terminal_activity(self, project, kind):
        if kind == "bell":
            if not self.is_project_visible(project):
                project.activity = "bell"
                self.projects_panel.update(project)
                self.sidebar_rail.refresh()
                self._alert(project, tr("Un terminal demande ton attention."), bell=True)
            return
        project.last_output = time.monotonic()
        if project is not self.active and project.activity not in ("bell", "running"):
            project.activity = "running"
            self.projects_panel.update(project)
            self.sidebar_rail.refresh()
        # Un terminal qui écrit, c'est souvent un fichier qui change : on rafraîchit (au plus 1 fois / 2 s).
        self.git_ctl.request(project, 2000, auto=True)

    def _tick_activity(self):
        now = time.monotonic()
        changed = False
        for project in self.projects:
            if project.activity == "running" and now - project.last_output > ACTIVITY_QUIET_SECONDS:
                project.activity = "done"
                self.projects_panel.update(project)
                changed = True
        if changed:
            self.sidebar_rail.refresh()
        return True

    def _withdraw_alert(self, project):
        project.last_alert = None
        self.app.withdraw_notification(f"done-{project.path}")

    def _alert(self, project, body, bell=False):
        active = project is self.active
        now = time.monotonic()
        if not alert_allowed(self.settings["notifications"], active, bell, project.last_alert, now):
            return
        project.last_alert = now
        label = safe_text(alert_label(project.path, (p.path for p in self.projects)))
        label = "".join(c if c.isprintable() else " " for c in label)
        if self.is_active():
            self.toast(body if active else f"{label} — {body}")
            return
        notification = Gio.Notification.new(f"Sidetty — {label}")
        icon = DATA_DIR / "icons/hicolor/scalable/apps/io.github.LambertMondo.Sidetty.svg"
        notification.set_icon(Gio.FileIcon.new(Gio.File.new_for_path(str(icon))))
        notification.set_body(body)
        notification.set_default_action_and_target("app.activate-project", GLib.Variant("s", project.path))
        self.app.send_notification(f"done-{project.path}", notification)

    def on_long_command_done(self, project, name, secs):
        name = "".join(c if c.isprintable() else " " for c in safe_text(name))
        self._alert(project, tr("{name} terminé ({duration})", name=name, duration=format_duration(secs)))
        if project is not self.active and project.activity != "bell":
            project.activity = "done"
            self.projects_panel.update(project)
            self.sidebar_rail.refresh()

    def _on_active_changed(self, *_args):
        if not self.is_active():
            self.cancel_hints()
            return
        if self.active is not None:
            if self.active.activity:
                self.active.activity = None
                self.projects_panel.update(self.active)
                self.sidebar_rail.refresh()
            view = self.current_view()
            if view is not None:
                view.clear_selected_done()
            self._withdraw_alert(self.active)
            self.git_ctl.request(self.active, 0)

    # -- divers -------------------------------------------------------------- #

    def current_view(self):
        return self.views.get(self.active.path) if self.active else None

    def _with_view(self, func):
        view = self.current_view()
        if view is not None:
            func(view)

    def open_document(self, key, title, subtitle, loader, icon="document-edit-symbolic", on_edit=None):
        self._with_view(lambda v: v.open_document(key, title, subtitle, loader, icon, on_edit=on_edit))

    def _on_window_key_pressed(self, _controller, keyval, _keycode, state):
        """Gère Alt+Maj+C et Alt+Maj+U en les laissant à Helix quand il est au premier plan."""
        if self._hints is not None or self._pane_mode is not None:
            return False
        if hasattr(self, "get_visible_dialog") and self.get_visible_dialog() is not None:
            return False
        mods = state & Gtk.accelerator_get_default_mod_mask()
        if mods != (Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SHIFT_MASK):
            return False
        if keyval in (Gdk.KEY_C, Gdk.KEY_c):
            letter = "C"
        elif keyval in (Gdk.KEY_U, Gdk.KEY_u):
            letter = "U"
        else:
            return False
        focus = self.get_focus()
        if isinstance(focus, Terminal) and letter in editor_mod.passthrough_keys(focus.foreground_process()):
            return False
        if letter == "C":
            self._focus_commit()
        else:
            self.start_hints()
        return True

    def open_helix_install(self, missing=False):
        """Installe Helix : sidetty le télécharge (réglage `helix_download`, par défaut), sinon un
        onglet s'ouvre avec la commande d'installation du système. `missing` : on y arrive parce
        qu'aucun éditeur n'a été trouvé."""
        if self.settings.get("helix_download", True) and editor_mod.helix_asset(platform.machine()) is not None:
            self._start_helix_download(missing)
        else:
            self._open_helix_install_terminal(missing)

    def _start_helix_download(self, missing):
        """Télécharge Helix hors du fil de l'interface (archive officielle, empreinte vérifiée), dans
        une fenêtre qui montre la progression, puis ouvre le fichier qui attendait un éditeur."""
        if self._helix_download is not None:
            self._helix_download.present()
            return
        self._helix_download = HelixDownload(
            self, missing, opens_file=self._pending_editor_target is not None, on_done=self._on_helix_downloaded
        )
        self._helix_download.present()

    def _on_helix_downloaded(self, ok):
        self._helix_download = None
        pending, self._pending_editor_target = self._pending_editor_target, None
        if not ok:
            return
        self.toast(tr("Helix est prêt : téléchargé et installé par sidetty."))
        if pending is not None:
            self._open_in_editor_from(*pending)

    def _open_helix_install_terminal(self, missing):
        """Onglet « Installer Helix » avec la commande d'installation du système déjà tapée (sans
        Entrée), quand sidetty ne télécharge pas Helix lui-même (`helix_download = false`)."""
        self._pending_editor_target = None
        cmd = editor_mod.helix_install_hint(editor_mod.distro_from_system())
        if cmd is None:
            self.toast(tr("Helix n'est pas installé : voir https://docs.helix-editor.com/install.html"))
            return
        view = self.current_view()
        if self.active is None or view is None:
            self.toast(tr("Pour installer Helix, lance dans un terminal : {cmd}", cmd=cmd))
            return
        view.new_tab(view.project_dir(), save=False, initial_input=cmd, custom_name=tr("Installer Helix"))
        if missing:
            self.toast(tr("Aucun éditeur trouvé : appuie sur Entrée dans ce terminal pour installer Helix (ton mot de passe sera demandé)."))
        else:
            self.toast(tr("Appuie sur Entrée dans ce terminal pour installer Helix (ton mot de passe sera demandé)."))

    def open_in_editor(self, target):
        """Ouvre `target` dans l'éditeur : réutilise celui déjà ouvert s'il tourne encore, sinon
        prend la place de l'aperçu s'il est ouvert, sinon ouvre un shell neuf."""
        preview = None
        if self.active is not None and self.preview_panel.get_visible() and self.active.viewer_path is not None:
            preview = max(240, self.preview_panel.get_width())
        self._open_in_editor_from(target, preview)

    def _open_in_editor_from(self, target, preview):
        """`open_in_editor`, avec `preview` = largeur de la colonne d'aperçu (en pixels) quand on
        ouvre le fichier affiché : l'éditeur prend alors la place de l'aperçu."""
        project = self.active
        view = self.current_view()
        if project is None or view is None:
            return
        argv = editor_mod.resolve_from_env(self.settings.get("editor"))
        if not argv:
            # Aucun éditeur trouvé : on propose d'installer Helix.
            self._pending_editor_target = (target, preview)
            self.open_helix_install(missing=True)
            return
        if not editor_mod.in_path(argv[0]):
            if os.path.basename(argv[0]) in ("hx", "helix"):
                self._pending_editor_target = (target, preview)
                self.open_helix_install(missing=True)
            else:
                self.toast(tr("Éditeur introuvable : {name}", name=argv[0]))
            return
        if not os.path.exists(target.file):
            self.toast(tr("Fichier introuvable dans le projet : {path}", path=target.file))
            return
        reuse_on = bool(self.settings.get("editor_reuse", True))
        if reuse_on:
            term = project.editor_terminal
            if term is not None and not term.has_exited and self._reuse_editor(project, view, term, argv, target, preview):
                return
        hint = editor_mod.command_hint(argv[0])
        configured = editor_mod.with_nano_multibuffer(
            editor_mod.apply_nano_defaults(editor_mod.apply_helix_theme(argv)),
            reuse_on,
        )
        line = editor_mod.shell_line(editor_mod.build_argv(configured, target))
        if preview is not None and self._spawn_editor_in_preview(project, view, line, preview):
            if hint is not None:
                self.toast(hint, timeout=6)
            return
        term = view.spawn_program(self.settings.get("editor_placement", "split"), line)
        if term is not None:
            project.editor_terminal = term
            if hint is not None:
                self.toast(hint, timeout=6)

    def _reuse_editor(self, project, view, term, argv, target, preview):
        """Ouvre `target` dans l'éditeur qui tourne déjà dans `term` (Helix, Vim, ou `nano -F`).
        Renvoie False si ce n'est pas possible : il faut alors lancer un nouvel éditeur."""
        fg = term.foreground_process()
        if fg not in editor_mod.process_names(argv):
            return False
        cmd = editor_mod.reuse_command(argv, target)
        if cmd is not None:
            if not view.reveal_terminal(term):
                return False
            term.feed_child(b"\x1b")

            def send_cmd(t=term, payload=f"{cmd}\r".encode("utf-8")):
                if not t.has_exited:
                    t.feed_child(payload)
                return False

            GLib.timeout_add(EDITOR_ESC_DELAY_MS, send_cmd)
        else:
            # nano : seulement s'il tourne vraiment avec -F (sinon Ctrl+R insérerait le fichier
            # dans le texte en cours), et sans rouvrir le fichier que sa barre de titre affiche.
            if os.path.isdir(target.file) or not editor_mod.has_nano_multibuffer(term.foreground_argv() or []):
                return False
            same_file = editor_mod.nano_title_shows(term.screen_top_text(), target.file)
            steps = editor_mod.nano_reuse_steps(argv, target, same_file=same_file)
            if steps is None or not view.reveal_terminal(term):
                return False
            if steps:
                term.feed_child(steps[0])
            for i, step in enumerate(steps[1:]):

                def send_step(t=term, payload=step):
                    if not t.has_exited:
                        t.feed_child(payload)
                    return False

                GLib.timeout_add(EDITOR_ESC_DELAY_MS + 80 * i, send_step)
        if preview is not None and project.preview_editor is term:
            # L'éditeur réutilisé remplace déjà l'aperçu : celui affiché se range (il reviendra
            # à la fermeture de l'éditeur).
            if project.viewer_path is not None:
                project.viewer_stash = (
                    project.viewer_path,
                    self.preview_panel.scroller.get_vadjustment().get_value(),
                )
            self.preview_panel.close_preview()
        return True

    def _spawn_editor_in_preview(self, project, view, line, width):
        """Lance l'éditeur à la place de la colonne d'aperçu : l'aperçu se ferme et un terminal de
        la même largeur s'ajoute à droite de l'onglet (ou s'ouvre en onglet temporaire si l'onglet
        actif n'est pas un terminal). `exec` remplace son shell par l'éditeur : quand on le quitte,
        le terminal se ferme et l'aperçu revient."""
        if not self.preview_panel.get_visible() or project.viewer_path is None:
            return False
        stash = (project.viewer_path, self.preview_panel.scroller.get_vadjustment().get_value())
        prev_page = (
            None
            if (view.current_tab() is not None and view.current_terminal() is not None)
            else view.tab_view.get_selected_page()
        )
        term = view.spawn_in_preview(line, width)
        if term is None:
            return False
        project.viewer_stash = stash
        project.viewer_prev_page = prev_page
        project.preview_editor = term
        project.editor_terminal = term
        term.connect("exited", lambda t: GLib.idle_add(self._on_preview_editor_exited, project, t))
        self.preview_panel.close_preview()
        self.save_state()
        return True

    def _on_preview_editor_exited(self, project, term):
        """L'éditeur ouvert à la place de l'aperçu s'est fermé : l'aperçu revient (rechargé)."""
        if project.preview_editor is not term:
            return False
        project.preview_editor = None
        stash, project.viewer_stash = project.viewer_stash, None
        prev_page, project.viewer_prev_page = project.viewer_prev_page, None
        view = self.views.get(project.path)
        if prev_page is not None and view is not None:
            tv = view.tab_view
            for i in range(tv.get_n_pages()):
                if tv.get_nth_page(i) is prev_page:
                    tv.set_selected_page(prev_page)
                    break
        if stash is not None and project.viewer_path is None:
            project.viewer_path, project.viewer_scroll = stash
            if self.active is project:
                self.preview_panel.set_project(project)
        return False

    def open_change_in_editor(self, change):
        """Ouvre le fichier d'une modification git dans l'éditeur, au début du premier bloc modifié."""
        project = self.active
        if project is None or not project.repo.is_repo or not project.repo.root:
            return
        repo = project.repo
        file_path = os.path.join(repo.root, change.path)

        def work():
            if change.group == "untracked":
                return None
            try:
                diff = repo.diff_change(change)
            except Exception:
                return None
            return editor_mod.first_hunk_line(diff)

        def done(line, _error):
            if self.active is not project:
                return
            self.open_in_editor(editor_mod.Target(file=file_path, line=line))

        run_async(work, done)

    def open_viewer_in_editor(self):
        """Ouvre dans l'éditeur le fichier affiché dans la colonne d'aperçu."""
        target = self.preview_panel.editor_target()
        if target is not None:
            self._open_in_editor_from(target, max(240, self.preview_panel.get_width()))

    def open_project_in_editor(self):
        """Ouvre le dossier du projet actif dans l'éditeur."""
        if self.active is not None:
            self.open_in_editor(editor_mod.Target(file=self.active.path))

    def run_user_command(self, cmd):
        """Lance une commande personnalisée (`[[commands]]`) dans le projet actif."""
        view = self.current_view()
        if view is None:
            return
        view.spawn_program(cmd["placement"], cmd["run"], custom_name=cmd["name"])

    def open_agent(self, agent):
        self._with_view(lambda v: v.open_agent(agent))

    def request_stop_agent(self, agent):
        try:
            pid = agent_mod.stop_target(agent)
        except agent_mod.StopError as exc:
            if exc.code == "already_finished":
                self._agent_stop_requests.pop(agent.key, None)
            self.toast(exc.message)
            return
        decision = agent_mod.stop_decision(self._agent_stop_requests.get(agent.key), time.monotonic())
        if decision == "already_requested":
            self.toast(tr("Arrêt déjà demandé : {name}", name=agent.name))
            return
        if decision == "ask_term":
            def do_stop():
                try:
                    agent_mod.stop_agent(agent, force=False)
                except agent_mod.StopError as exc:
                    if exc.code == "already_finished":
                        self._agent_stop_requests.pop(agent.key, None)
                    self.toast(exc.message)
                    return
                self._agent_stop_requests[agent.key] = time.monotonic()
                self.toast(tr("Arrêt demandé : {name}", name=agent.name))
                self.agents_ctl.scan(all_projects=False)

            self.confirm(
                tr("Arrêter l'agent ?"),
                tr("sidetty va envoyer un signal d'arrêt (SIGTERM) à « {name} » (PID {pid}).", name=agent.name, pid=pid),
                tr("Arrêter"),
                do_stop,
            )
            return

        def do_kill():
            try:
                agent_mod.stop_agent(agent, force=True)
            except agent_mod.StopError as exc:
                if exc.code == "already_finished":
                    self._agent_stop_requests.pop(agent.key, None)
                self.toast(exc.message)
                return
            self._agent_stop_requests.pop(agent.key, None)
            self.toast(tr("Arrêt forcé : {name}", name=agent.name))
            self.agents_ctl.scan(all_projects=False)

        self.confirm(
            tr("L'agent ne répond pas"),
            tr("Forcer l'arrêt de « {name} » (SIGKILL) ?", name=agent.name),
            tr("Forcer l'arrêt"),
            do_kill,
        )

    def on_agents_scanned(self, by_project):
        now = int(time.time())
        by_path = {p.path: p for p in self.projects}
        for path, items in by_project.items():
            project = by_path.get(path)
            if project is None:
                continue
            project.agents = items
            for agent in items:
                if not agent.is_active:
                    self._agent_stop_requests.pop(agent.key, None)
            n = agent_mod.active_count(items)
            if n > 0:
                project.last_active_agent = now
            elif project.last_active_agent is not None and now - project.last_active_agent >= agent_mod.GRACE_SECS:
                project.last_active_agent = None
            if project.active_agents != n:
                project.active_agents = n
                self.projects_panel.update(project)
            view = self.views.get(path)
            if view is not None:
                view.refresh_agents(items)
        if self.active is not None:
            self.agents_panel.update(self.active)
        self.sidebar_rail.refresh()

    def _focus_agents(self):
        if not self.settings.get("agents", True):
            return
        if self.agents_panel.get_visible() and self.agents_panel.visible_agents:
            self.set_sidebar_collapsed(False)
            self.expand_card("agents")
            self.agents_panel.focus_list()
        else:
            self.show_agent_history()

    def expand_and_focus_agents(self):
        self.set_sidebar_collapsed(False)
        self.expand_card("agents")
        if self.agents_panel.get_visible() and self.agents_panel.visible_agents:
            self.agents_panel.focus_list()

    def expand_and_focus_git(self):
        self.set_sidebar_collapsed(False)
        self.expand_card("git")
        self.git_panel.focus_changes()

    def _update_title(self):
        project = self.active
        if project is None:
            self.title_widget.set_title("Sidetty")
            self.title_widget.set_subtitle("")
            self.set_title("Sidetty")
            return
        st = project.status
        safe_name = safe_text(project.name)
        subtitle = safe_text(shorten_home(project.path))
        if st is not None and st.branch:
            subtitle += f"  ·  {display_ref(st.branch)}"
        self.title_widget.set_title(safe_name)
        self.title_widget.set_subtitle(subtitle)
        self.set_title(f"{safe_name} — Sidetty")

    def _focus_commit(self):
        self.set_sidebar_collapsed(False)
        self.expand_card("git")
        self.git_panel.focus_message()

    def _focus_direction(self, dx, dy):
        if self.preview_panel.get_visible() and self.preview_panel.has_preview_focus():
            if dx < 0:
                view = self.current_view()
                if view is not None:
                    view.focus_current()
            return
        view = self.current_view()
        tab = view.current_tab() if view else None
        moved = tab.focus_direction(dx, dy) if tab is not None else False
        if not moved and dx > 0 and self.preview_panel.get_visible():
            self.preview_panel.focus_view()

    # -- mode clavier de déplacement / redimensionnement de panneau (partie C) #

    def _enter_pane_mode(self, kind):
        self._exit_pane_mode()
        view = self.current_view()
        tab = view.current_tab() if view is not None else None
        if tab is None or tab.active is None or len(tab.terminals()) < 2:
            self.toast(tr("Il faut au moins deux panneaux"))
            return
        if tab.zoomed:
            tab.unzoom(rebalance=False)
        tab.cancel_rebalance()
        pane = tab._pane_of(tab.active)
        if pane is not None:
            pane.add_css_class("terminal-pane-mode")
        hint = (
            tr("Flèches : déplacer le panneau · Entrée/Échap : terminer")
            if kind == "move"
            else tr("Flèches : redimensionner le panneau · Entrée/Échap : terminer")
        )
        view.show_pane_mode_banner(hint)

        keys = Gtk.EventControllerKey()
        keys.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        keys.connect("key-pressed", self._on_pane_mode_key)
        self.add_controller(keys)

        click = Gtk.GestureClick(button=0)
        click.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        click.connect("pressed", self._on_pane_mode_click)
        self.add_controller(click)

        self._pane_mode = {
            "kind": kind,
            "view": view,
            "tab": tab,
            "pane": pane,
            "changed": False,
            "keys": keys,
            "click": click,
        }
        GLib.idle_add(tab.focus_active)

    def _exit_pane_mode(self):
        mode = self._pane_mode
        if mode is None:
            return
        self._pane_mode = None
        self.remove_controller(mode["keys"])
        self.remove_controller(mode["click"])
        pane = mode.get("pane")
        if pane is not None:
            pane.remove_css_class("terminal-pane-mode")
        mode["view"].hide_pane_mode_banner()
        if mode["kind"] == "resize" and mode["changed"]:
            self.save_state()
        GLib.idle_add(mode["tab"].focus_active)

    def _on_pane_mode_key(self, _controller, keyval, _keycode, _state):
        mode = self._pane_mode
        if mode is None:
            return False
        if keyval in (Gdk.KEY_Return, Gdk.KEY_KP_Enter, Gdk.KEY_Escape):
            self._exit_pane_mode()
            return True
        tab = mode["tab"]
        if len(tab.terminals()) < 2:
            self._exit_pane_mode()
            return True
        kind = mode["kind"]
        H, V = Gtk.Orientation.HORIZONTAL, Gtk.Orientation.VERTICAL
        if keyval in (Gdk.KEY_Left, Gdk.KEY_KP_Left):
            if kind == "move":
                if tab.swap_direction(-1, 0):
                    self.save_state()
            elif tab.resize_active(H, False):
                mode["changed"] = True
        elif keyval in (Gdk.KEY_Right, Gdk.KEY_KP_Right):
            if kind == "move":
                if tab.swap_direction(1, 0):
                    self.save_state()
            elif tab.resize_active(H, True):
                mode["changed"] = True
        elif keyval in (Gdk.KEY_Up, Gdk.KEY_KP_Up):
            if kind == "move":
                if tab.swap_direction(0, -1):
                    self.save_state()
            elif tab.resize_active(V, False):
                mode["changed"] = True
        elif keyval in (Gdk.KEY_Down, Gdk.KEY_KP_Down):
            if kind == "move":
                if tab.swap_direction(0, 1):
                    self.save_state()
            elif tab.resize_active(V, True):
                mode["changed"] = True
        return True

    def _on_pane_mode_click(self, gesture, _n_press, _x, _y):
        if self._pane_mode is not None:
            gesture.set_state(Gtk.EventSequenceState.CLAIMED)
            self._exit_pane_mode()

    def open_preview(self, rel_path, line=None):
        self.preview_panel.open_file(rel_path, line=line)

    def open_commit(self, commit):
        if self.active is None:
            return
        repo = self.active.repo
        self.open_document(
            f"commit:{commit.sha}",
            f"{commit.sha[:7]} {safe_text(commit.subject)[:28]}",
            f"{commit.sha[:10]} · {safe_text(commit.author)} · {format_date(commit.date)}",
            lambda: repo.show_commit(commit.sha),
            icon="emblem-documents-symbolic",
        )

    @staticmethod
    def _find_change_for_path(project, canon_path):
        st = project.status
        if st is None or not project.repo.is_repo or not project.repo.root:
            return None
        repo_root = os.path.realpath(project.repo.root)
        try:
            common = os.path.commonpath([repo_root, canon_path])
        except ValueError:
            return None
        if common != repo_root or canon_path == repo_root:
            return None
        rel_repo = os.path.relpath(canon_path, repo_root).replace(os.sep, "/")
        for change in (*st.conflicts, *st.staged, *st.unstaged, *st.untracked):
            if change.path == rel_repo:
                return change
        return None

    def open_link(self, link, cwd=None, in_editor=None):
        if link is None:
            return
        if link.kind == "url":
            uri = link.text.strip()
            if not uri:
                return
            if "://" not in uri:
                uri = "https://" + uri
            Gtk.UriLauncher.new(uri).launch(self, None, None, None)
            return
        project = self.active
        if project is None:
            return
        if link.kind == "path":
            resolved = links_mod.resolve_path(link.text, cwd or project.path, project.path)
            if resolved is None:
                self.toast(tr("Fichier introuvable dans le projet : {path}", path=link.text))
                return
            canon, rel_proj = resolved
            if in_editor is None:
                in_editor = self.settings.get("path_links", "preview") == "editor"
            if in_editor:
                self.open_in_editor(editor_mod.Target(file=canon, line=link.line, col=link.col))
                return
            if link.line is None:
                change = self._find_change_for_path(project, canon)
                if change is not None:
                    self.git_panel.open_diff(change)
                    return
            self.open_preview(rel_proj, line=link.line)
            return
        if link.kind == "commit":
            sha = link.text
            repo = project.repo
            if not repo.is_repo:
                self.toast(tr("Commit introuvable : {sha}", sha=sha))
                return

            def done(commit, error):
                if self.active is not project:
                    return
                if error is not None or commit is None:
                    self.toast(tr("Commit introuvable : {sha}", sha=sha))
                    return
                self.open_commit(commit)

            run_async(lambda: repo.lookup_commit(sha), done)

    def start_hints(self):
        self.cancel_hints()
        project = self.active
        view = self.current_view()
        tab = view.current_tab() if view is not None else None
        terminal = tab.active if tab is not None else None
        pane = TerminalTab._pane_of(terminal) if terminal is not None else None
        if project is None or terminal is None or pane is None:
            self.toast(tr("Aucun lien, chemin ou commit visible"))
            return
        cwd = terminal.current_dir()
        candidates = []
        for link, segments in terminal.visible_links():
            if link.kind == "path" and links_mod.resolve_path(link.text, cwd, project.path) is None:
                continue
            candidates.append((link, segments))
        if not candidates:
            self.toast(tr("Aucun lien, chemin ou commit visible"))
            return
        labels = links_mod.hint_labels(len(candidates))
        items = [(label, link, segments) for (link, segments), label in zip(candidates, labels)]
        key_ctl = Gtk.EventControllerKey()
        key_ctl.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        key_ctl.connect("key-pressed", self._on_hints_key_pressed)
        click_ctl = Gtk.GestureClick(button=0)
        click_ctl.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        click_ctl.connect("pressed", self._on_hints_click)
        self.add_controller(key_ctl)
        self.add_controller(click_ctl)
        unmap_id = terminal.connect("unmap", lambda *_: self.cancel_hints())
        self._hints = {
            "terminal": terminal,
            "overlay": pane.hints_overlay,
            "items": items,
            "typed": "",
            "key_ctl": key_ctl,
            "click_ctl": click_ctl,
            "unmap_id": unmap_id,
        }
        terminal.grab_focus()
        pane.hints_overlay.show_hints(items, fg_spec=self.terminal_colors().get("foreground"))

    def cancel_hints(self):
        state = self._hints
        if state is None:
            return
        self._hints = None
        state["overlay"].clear()
        self.remove_controller(state["key_ctl"])
        self.remove_controller(state["click_ctl"])
        try:
            state["terminal"].disconnect(state["unmap_id"])
        except Exception:
            pass

    def _on_hints_key_pressed(self, _controller, keyval, _keycode, state):
        if self._hints is None:
            return False
        if keyval in _HINT_MODIFIER_KEYVALS:
            return False
        if keyval == Gdk.KEY_Escape:
            self.cancel_hints()
            return True
        if keyval == Gdk.KEY_BackSpace:
            self._hints["typed"] = self._hints["typed"][:-1]
            self._hints["overlay"].update_typed(self._hints["typed"])
            return True
        mods = state & Gtk.accelerator_get_default_mod_mask()
        forbidden = Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SUPER_MASK
        if mods & forbidden:
            self.cancel_hints()
            return True
        uni = Gdk.keyval_to_unicode(keyval)
        if not uni:
            self.cancel_hints()
            return True
        ch = chr(uni)
        if not ("a" <= ch <= "z" or "A" <= ch <= "Z"):
            self.cancel_hints()
            return True
        if mods & Gdk.ModifierType.SHIFT_MASK:
            ch = ch.upper()
        new_typed = self._hints["typed"] + ch
        prefix = new_typed.lower()
        items = self._hints["items"]
        exact = next((link for label, link, _segs in items if label == prefix), None)
        if exact is not None:
            copy = any(c.isupper() for c in new_typed)
            terminal = self._hints["terminal"]
            self.cancel_hints()
            if copy:
                text = exact.copy_text()
                self.get_clipboard().set(text)
                self.toast(tr("Copié : {text}", text=text))
            else:
                self.open_link(exact, cwd=terminal.current_dir())
            return True
        if any(label.startswith(prefix) for label, _link, _segs in items):
            self._hints["typed"] = new_typed
            self._hints["overlay"].update_typed(new_typed)
            return True
        self.cancel_hints()
        return True

    def _on_hints_click(self, gesture, _n_press, _x, _y):
        if self._hints is not None:
            self.cancel_hints()
            gesture.set_state(Gtk.EventSequenceState.CLAIMED)

    def _close_preview(self):
        if self.preview_panel.get_visible():
            self.preview_panel.close_preview()

    def on_preview_shown(self):
        def apply_pos():
            total = self.workspace_paned.get_width()
            if total <= 0:
                return False
            desired = int(self._viewer_width) if self._viewer_width else int(total * 0.45)
            desired = max(240, min(desired, max(240, total - 240)))
            self.workspace_paned.set_position(max(240, total - desired))
            return False

        GLib.idle_add(apply_pos)

    def on_preview_closed(self):
        total = self.workspace_paned.get_width()
        pos = self.workspace_paned.get_position()
        if total > 0 and 0 < pos < total:
            self._viewer_width = max(240, total - pos)
        view = self.current_view()
        if view is not None:
            GLib.idle_add(view.focus_current)

    def _refresh_all(self):
        if self.active is not None:
            self.active.project_files = None
        self.git_ctl.request(self.active, 0)
        self.git_panel.graph.reload(force=True)
        self.git_panel.refresh_active_tab()

    def _focus_git_tab(self, tab_name):
        self.set_sidebar_collapsed(False)
        self.expand_card("git")
        self.git_panel.set_tab(tab_name, focus=True)

    def _open_folder(self):
        if self.active is not None:
            Gtk.FileLauncher.new(Gio.File.new_for_path(self.active.path)).launch(self, None, None, None)

    def is_dark(self):
        return Adw.StyleManager.get_default().get_dark()

    def terminal_colors(self):
        """Couleurs du terminal : le thème choisi, ou Adwaita clair/sombre selon le système."""
        theme = self.themes.get(self.theme_id)
        if theme is None:
            theme = self.themes["adwaita-dark" if self.is_dark() else "adwaita-light"]
        return theme

    def apply_color_scheme(self):
        """Un thème clair ou sombre impose le même mode à l'interface ; « système » le laisse libre."""
        theme = self.themes.get(self.theme_id)
        manager = Adw.StyleManager.get_default()
        if theme is None:
            configured = str(self.settings.get("theme", "system")).lower()
            manager.set_color_scheme(
                {"dark": Adw.ColorScheme.FORCE_DARK, "light": Adw.ColorScheme.FORCE_LIGHT}.get(configured, Adw.ColorScheme.DEFAULT)
            )
        else:
            manager.set_color_scheme(Adw.ColorScheme.FORCE_DARK if theme_store.is_dark(theme) else Adw.ColorScheme.FORCE_LIGHT)

    def preview_theme(self, theme_id):
        """Applique un thème en aperçu sans enregistrer ni afficher de toast."""
        self.theme_id = theme_id if theme_id in self.themes else "system"
        self.apply_color_scheme()
        self._on_theme_changed()

    def set_theme(self, theme_id):
        self.theme_id = theme_id if theme_id in self.themes else "system"
        self.lookup_action("theme").set_state(GLib.Variant("s", self.theme_id))
        self.apply_color_scheme()
        self._on_theme_changed()
        name = self.themes[self.theme_id].get("name", self.theme_id) if self.theme_id in self.themes else tr("Système")
        self.toast(tr("Thème : {name}", name=name))
        self.save_state()

    def set_agents_enabled(self, enabled):
        self.settings["agents"] = bool(enabled)
        if enabled:
            self.agents_ctl.start()
            self.agents_ctl.scan(all_projects=True)
        else:
            self.agents_ctl.stop()
            for project in self.projects:
                project.agents = []
                project.active_agents = 0
                project.last_active_agent = None
                self.projects_panel.update(project)
            self.agents_panel.update(self.active)
            self.sidebar_rail.refresh()

    def show_setup_assistant(self):
        from .ui.dialogs.setup_window import SetupWindow

        def on_done(*, skipped, outcome, lang_changed, errors):
            if skipped:
                self.lookup_action("theme").set_state(GLib.Variant("s", self.theme_id))
                return
            self.theme_id = outcome.theme_id if outcome.theme_id in self.themes else "system"
            self.lookup_action("theme").set_state(GLib.Variant("s", self.theme_id))
            self.apply_color_scheme()
            self._on_theme_changed()
            self.set_agents_enabled(outcome.agents_enabled)
            for title, details in errors:
                self.show_error(title, details)
            if lang_changed:
                self.toast(tr("La langue change au prochain lancement"))
            if outcome.install_helix:
                self.open_helix_install()

        SetupWindow(
            self.app,
            first_run_mode=False,
            parent=self,
            on_done=on_done,
            on_preview_theme=self.preview_theme,
        ).present()

    def _on_theme_changed(self, *_args):
        colors = self.terminal_colors()
        dark = self.is_dark()
        for view in self.views.values():
            for terminal in view.terminals():
                terminal.apply_theme(colors)
            view.apply_theme(dark)
        self.git_panel.graph.list.queue_draw()
        self.preview_panel.apply_theme(dark)

    # -- barre latérale : rail fin (partie A) et repli des cartes (partie B) -- #

    def _on_sidebar_button_toggled(self, button):
        if self._syncing_sidebar:
            return
        self.set_sidebar_collapsed(not button.get_active())

    def _on_paned_position(self, *_args):
        if self._syncing_paned:
            return
        pos = self.paned.get_position()
        if self._sidebar_collapsed:
            if pos != 44:
                self._syncing_paned = True
                self.paned.set_position(44)
                self._syncing_paned = False
        elif pos >= 200:
            self._expanded_sidebar_width = pos

    def _apply_sidebar_mode(self, save=True):
        self._syncing_sidebar = True
        self.sidebar_button.set_active(not self._sidebar_collapsed)
        self._syncing_sidebar = False

        self._syncing_paned = True
        if self._sidebar_collapsed:
            self.sidebar_stack.set_visible_child_name("rail")
            self.sidebar_stack.set_size_request(44, -1)
            self.paned.set_position(44)
            self.sidebar_rail.refresh()
        else:
            self.sidebar_stack.set_visible_child_name("full")
            self.sidebar_stack.set_size_request(250, -1)
            self.paned.set_position(int(self._expanded_sidebar_width))
        self._syncing_paned = False
        if save:
            self.save_state()

    def set_sidebar_collapsed(self, collapsed):
        collapsed = bool(collapsed)
        if collapsed == self._sidebar_collapsed:
            return
        if collapsed:
            pos = self.paned.get_position()
            if pos >= 200:
                self._expanded_sidebar_width = pos
        self._sidebar_collapsed = collapsed
        self._apply_sidebar_mode(save=True)
        if collapsed:
            # Le focus clavier ne va jamais dans le rail.
            view = self.current_view()
            if view is not None:
                GLib.idle_add(view.focus_current)

    def _apply_collapsed_cards(self):
        self.projects_panel.set_collapsed("projects" in self._collapsed_cards)
        self.agents_panel.set_collapsed("agents" in self._collapsed_cards)
        self.git_panel.set_cards_collapsed("git" in self._collapsed_cards, "graph" in self._collapsed_cards)

    def toggle_card(self, card, expand_sidebar=False):
        if expand_sidebar and self._sidebar_collapsed:
            self.set_sidebar_collapsed(False)
        if card in self._collapsed_cards:
            self._collapsed_cards.remove(card)
        else:
            self._collapsed_cards.add(card)
        self._apply_collapsed_cards()
        self.save_state()

    def expand_card(self, card):
        if card in self._collapsed_cards:
            self._collapsed_cards.remove(card)
            self._apply_collapsed_cards()
            self.save_state()

    def _open_branches(self):
        self.set_sidebar_collapsed(False)
        self.expand_card("git")
        self.git_panel.open_branches()

    def _open_project_from_palette(self, project):
        self.set_sidebar_collapsed(False)
        self.activate_project(project)

    def _focus_git_panel(self):
        self.set_sidebar_collapsed(False)
        self.expand_card("git")
        self.git_panel.focus_changes()

    def _adjust_sidebar(self, delta):
        self.set_sidebar_collapsed(False)
        pos = max(250, min(self.paned.get_position() + delta, self.get_width() - 300))
        self._expanded_sidebar_width = pos
        self.paned.set_position(pos)

    def _adjust_projects(self, delta):
        self.set_sidebar_collapsed(False)
        self.expand_card("projects")
        self.projects_panel.adjust_height(delta)
        self.save_state()

    def _adjust_graph(self, delta):
        self.set_sidebar_collapsed(False)
        self.expand_card("git")
        self.expand_card("graph")
        self.git_panel.adjust_graph(delta)

    # -- palette de commandes ------------------------------------------------- #

    def palette_entries(self):
        """Les mêmes commandes, dans le même ordre, que la version terminal."""
        act = lambda name: (lambda: self.activate_action(name, None))  # noqa: E731
        git = lambda name: (lambda: self.git_panel.activate_action(f"git.{name}", None))  # noqa: E731
        entries = [
            (tr("Terminal : nouvel onglet"), tr("Alt+Maj+T"), act("win.new-tab")),
            (tr("Terminal : diviser à droite"), tr("Alt+Maj+D"), act("win.split-right")),
            (tr("Terminal : diviser en bas"), tr("Alt+Maj+E"), act("win.split-down")),
            (tr("Terminal : fermer le panneau"), tr("Alt+Maj+W"), act("win.close-pane")),
            (tr("Terminal : fermer l'onglet"), "", lambda: self._with_view(lambda v: v.close_current_tab())),
            (tr("Terminal : plein écran du panneau"), tr("Alt+Maj+Z"), act("win.zoom-pane")),
            (tr("Terminal : égaliser les panneaux"), "", act("win.equalize")),
            (tr("Terminal : onglet suivant"), tr("Alt+Maj+N"), act("win.next-tab")),
            (tr("Terminal : onglet précédent"), tr("Alt+Maj+P"), act("win.prev-tab")),
            (tr("Terminal : rechercher dans l'historique"), tr("Alt+Maj+S"), act("win.search-terminal")),
            (tr("Terminal : renommer l'onglet…"), "", act("win.rename-tab")),
            (tr("Terminal : déplacer l'onglet à gauche"), "", act("win.move-tab-left")),
            (tr("Terminal : déplacer l'onglet à droite"), "", act("win.move-tab-right")),
            (tr("Terminal : déplacer le panneau (flèches)"), "", act("win.move-pane-mode")),
            (tr("Terminal : redimensionner le panneau (flèches)"), "", act("win.resize-pane-mode")),
            (tr("Terminal : étiqueter les liens, chemins et commits"), tr("Alt+Maj+U"), act("win.terminal-hints")),
            (tr("Projet : ajouter un dossier…"), tr("Alt+Maj+O"), act("win.add-project")),
            (tr("Projet : suivant"), tr("Alt+Maj+PgSuiv"), act("win.next-project")),
            (tr("Projet : précédent"), tr("Alt+Maj+PgPréc"), act("win.prev-project")),
            (tr("Projet : nouveau worktree…"), "", act("win.new-worktree")),
            (tr("Projet : ouvrir un worktree…"), "", act("win.open-worktree")),
        ]
        if self.active is not None and self.active.worktree_of is not None:
            entries.append((tr("Projet : supprimer le worktree…"), "", act("win.remove-worktree")))
        for project in self.projects:
            entries.append((tr("Projet : ouvrir « {name} »", name=project.name), "", lambda p=project: self._open_project_from_palette(p)))
        if self.settings.get("agents", True):
            for agent in self.agents_panel.visible_agents:
                entries.append((tr("Agents : {name}", name=agent.name), "", lambda a=agent: self.open_agent(a)))
            for agent in self.agents_panel.visible_agents:
                if agent_mod.is_stoppable(agent):
                    entries.append(
                        (tr("Agents : arrêter « {name} »", name=agent.name), "", lambda a=agent: self.request_stop_agent(a))
                    )
            entries.append((tr("Agents : historique du projet"), tr("Alt+Maj+A"), self.show_agent_history))
            entries.append((tr("Agents : instructions pour les IA"), "", self.show_agent_instructions))
        entries += [
            (tr("Git : aller au panneau git"), tr("Alt+Maj+G"), act("win.git-panel")),
            (tr("Git : vue des modifications"), "", act("win.git-changes")),
            (tr("Fichiers : arborescence du projet"), tr("Alt+Maj+F"), act("win.files-tree")),
            (tr("Fichiers : documents Markdown"), "", act("win.files-markdown")),
            (tr("Fichiers : ouvrir un fichier…"), tr("Alt+Maj+L"), act("win.quick-open")),
            (tr("Fichiers : rechercher dans le projet…"), tr("Alt+Maj+M"), act("win.search-project")),
        ]
        if self.preview_panel.get_visible():
            entries.append((tr("Aperçu : fermer"), "", act("win.close-viewer")))
            entries.append((tr("Éditeur : ouvrir le fichier affiché"), "", act("win.editor-open-viewed")))
        entries.append((tr("Éditeur : ouvrir le projet"), "", act("win.editor-open-project")))
        if not editor_mod.helix_available():
            entries.append((tr("Éditeur : installer Helix…"), "", act("win.install-helix")))
        for cmd in self.settings.get("commands", ()):
            entries.append((tr("Commande : {name}", name=cmd["name"]), "", lambda c=cmd: self.run_user_command(c)))
        entries += [
            (tr("Git : écrire le message de commit"), tr("Alt+Maj+C"), act("win.focus-commit")),
            (tr("Git : commit"), "", git("commit")),
            (tr("Git : commit et push"), "", git("commit-push")),
            (tr("Git : modifier le dernier commit (amend)"), "", git("commit-amend")),
        ]
        if self.git_panel.has_ai():
            entries.append((tr("Git : rédiger le message avec Claude"), "", self.git_panel.generate_message))
        entries += [
            (tr("Git : synchroniser (pull puis push)"), "", git("sync")),
            (tr("Git : pull"), "", git("pull")),
            (tr("Git : push"), "", git("push")),
            (tr("Git : fetch"), "", git("fetch")),
            (tr("Git : branches…"), "", self._open_branches),
            (tr("Git : tout indexer"), "", git("stage-all")),
            (tr("Git : tout retirer de l'index"), "", git("unstage-all")),
            (tr("Git : remiser les modifications (stash)"), "", git("stash")),
            (tr("Git : appliquer la dernière remise (stash pop)"), "", git("stash-pop")),
            (tr("Git : actualiser"), tr("Alt+Maj+R"), act("win.refresh-git")),
            (
                tr("Git : graphe, branche courante seulement") if self.git_panel.graph.all_branches else tr("Git : graphe, toutes les branches"),
                "",
                lambda: self.git_panel.graph.all_toggle.set_active(not self.git_panel.graph.all_branches),
            ),
            (tr("Affichage : barre latérale"), tr("Alt+Maj+B"), act("win.toggle-sidebar")),
            (tr("Affichage : replier ou déplier la carte {name}", name=tr("Projets")), "", lambda: self.toggle_card("projects", expand_sidebar=True)),
            (tr("Affichage : replier ou déplier la carte {name}", name=tr("Agents")), "", lambda: self.toggle_card("agents", expand_sidebar=True)),
            (tr("Affichage : replier ou déplier la carte {name}", name="Git"), "", lambda: self.toggle_card("git", expand_sidebar=True)),
            (tr("Affichage : replier ou déplier la carte {name}", name=tr("Graphe")), "", lambda: self.toggle_card("graph", expand_sidebar=True)),
            (tr("Affichage : élargir la barre latérale"), "", act("win.sidebar-wider")),
            (tr("Affichage : rétrécir la barre latérale"), "", act("win.sidebar-narrower")),
            (tr("Affichage : agrandir le panneau Projets"), tr("Alt+Maj+J"), act("win.projects-bigger")),
            (tr("Affichage : réduire le panneau Projets"), tr("Alt+Maj+K"), act("win.projects-smaller")),
            (tr("Affichage : hauteur automatique du panneau Projets"), "", act("win.projects-auto")),
            (tr("Affichage : agrandir le graphe"), "", act("win.graph-bigger")),
            (tr("Affichage : réduire le graphe"), "", act("win.graph-smaller")),
            (tr("Affichage : thème…"), "", act("win.theme-menu")),
            (tr("Réglages : assistant de configuration…"), "", act("win.setup-assistant")),
        ]
        if nested.remembered(self.settings.get("nested_launch")) is not None:
            entries.append((tr("Réglages : sidetty dans sidetty, redemander à chaque fois"), "", self._nested_ask_again))
        entries.append((tr("Aide : raccourcis clavier"), tr("Alt+Maj+H"), act("win.shortcuts")))
        if self._update_release is not None:
            version = self._update_release[0]
            entries += [
                (tr("Mise à jour : installer sidetty {version}", version=version), "", self._install_update),
                (tr("Mise à jour : nouveautés de sidetty {version}", version=version), "", self._open_update_notes),
                (tr("Mise à jour : ignorer la version {version}", version=version), "", self._skip_update),
            ]
        entries.append((tr("Quitter sidetty"), tr("Alt+Maj+Q"), lambda: self.close()))
        return entries

    def show_palette(self):
        CommandPalette(self.palette_entries()).present(self)

    def load_project_files(self, project, on_done):
        """Calcule la liste des fichiers du projet hors du fil GTK et la met en cache."""
        if project.project_files is not None:
            on_done(project.project_files)
            return
        project._project_files_callbacks.append(on_done)
        if project.project_files_inflight:
            return
        project.project_files_inflight = True
        root = project.path
        is_repo = project.repo.is_repo

        def done(result, error):
            project.project_files_inflight = False
            files = result if (error is None and result is not None) else []
            project.project_files = files
            callbacks = project._project_files_callbacks[:]
            project._project_files_callbacks.clear()
            for cb in callbacks:
                cb(files)

        run_async(lambda: files_mod.list_project_files(root, is_repo), done)

    def open_project_file(self, rel_path, line=None, col=None, alt=False):
        """Ouvre un fichier du projet selon `path_links` (aperçu ou éditeur), inversé si `alt`."""
        if self.active is None:
            return
        in_editor = (self.settings.get("path_links", "preview") == "editor") ^ bool(alt)
        if in_editor:
            full = os.path.join(self.active.path, rel_path)
            self.open_in_editor(editor_mod.Target(file=full, line=line, col=col))
        else:
            self.open_preview(rel_path, line=line)

    def show_quick_open(self):
        if self.active is None:
            self.toast(tr("Aucun projet ouvert"))
            return
        QuickOpenDialog(self, self.active).present(self)

    def show_project_search(self):
        if self.active is None:
            self.toast(tr("Aucun projet ouvert"))
            return
        ProjectSearchDialog(self, self.active).present(self)

    def show_theme_palette(self):
        mark = lambda tid: "✓" if self.theme_id == tid else ""  # noqa: E731
        entries = [(tr("Système (Adwaita clair ou sombre)"), mark("system"), lambda: self.set_theme("system"))]
        for theme_id, theme in self.themes.items():
            entries.append((theme.get("name", theme_id), mark(theme_id), lambda t=theme_id: self.set_theme(t)))
        CommandPalette(entries, title=tr("Thème"), placeholder=tr("Filtrer les thèmes")).present(self)

    # -- worktrees ----------------------------------------------------------- #

    def _active_git_repo(self):
        project = self.active
        if project is None:
            return None, None
        if not project.repo.is_repo:
            self.toast(tr("Ce dossier n'est pas un dépôt git") if project.repo.discovered else tr("Lecture du dépôt…"))
            return None, None
        return project, project.repo

    def show_new_worktree(self, initial_branch=None, initial_branches=None):
        project, repo = self._active_git_repo()
        if project is None:
            return
        main_repo = project.worktree_of or os.path.realpath(repo.root)
        branches = list(initial_branches) if initial_branches is not None else []

        def mode_for(name):
            locals_set = {b.name for b in branches if not b.remote}
            remotes_set = {b.name for b in branches if b.remote}
            return worktree_mod.resolve_add_mode(name, locals_set, remotes_set)

        def default_folder_for(name):
            trimmed = name.strip()
            if not trimmed:
                return ""
            mode = mode_for(trimmed)
            fb = worktree_mod.folder_branch_name(trimmed, mode)
            return worktree_mod.default_folder(main_repo, fb)

        dialog = Adw.Dialog(title=tr("Nouveau worktree"), content_width=520)
        box = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=8,
            margin_top=12,
            margin_bottom=12,
            margin_start=14,
            margin_end=14,
        )

        branch_label = Gtk.Label(label=tr("Branche"), xalign=0)
        branch_label.add_css_class("heading")
        branch_entry = Gtk.Entry(text=(initial_branch or "").strip())

        suggestions_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.SINGLE)
        suggestions_list.add_css_class("navigation-sidebar")
        suggestions_scroller = Gtk.ScrolledWindow(
            hscrollbar_policy=Gtk.PolicyType.NEVER,
            propagate_natural_height=True,
            max_content_height=160,
        )
        suggestions_scroller.set_child(suggestions_list)

        folder_label = Gtk.Label(label=tr("Dossier"), xalign=0)
        folder_label.add_css_class("heading")
        folder_entry = Gtk.Entry(text=default_folder_for(branch_entry.get_text()))

        folder_state = {"edited": False, "updating": False}

        def sync_folder():
            if folder_state["edited"]:
                return
            folder_state["updating"] = True
            folder_entry.set_text(default_folder_for(branch_entry.get_text()))
            folder_state["updating"] = False

        def rebuild_suggestions():
            child = suggestions_list.get_first_child()
            while child is not None:
                nxt = child.get_next_sibling()
                suggestions_list.remove(child)
                child = nxt
            needle = branch_entry.get_text().strip().lower()
            shown = 0
            for br in branches:
                if needle and needle not in br.name.lower():
                    continue
                row = Gtk.ListBoxRow()
                row.branch_name = br.name
                row_box = Gtk.Box(spacing=8, margin_start=6, margin_end=6, margin_top=3, margin_bottom=3)
                lbl = Gtk.Label(label=display_ref(br.name), xalign=0, hexpand=True)
                row_box.append(lbl)
                if br.worktree_path:
                    wt_name = os.path.basename(br.worktree_path.rstrip(os.sep)) or br.worktree_path
                    wt_lbl = Gtk.Label(label=f"⎇ {safe_text(wt_name)}")
                    wt_lbl.add_css_class("dim-label")
                    wt_lbl.add_css_class("caption")
                    row_box.append(wt_lbl)
                row.set_child(row_box)
                suggestions_list.append(row)
                shown += 1
                if shown >= 50:
                    break
            suggestions_scroller.set_visible(shown > 0)

        def on_branch_changed(_entry):
            sync_folder()
            rebuild_suggestions()

        def on_folder_changed(_entry):
            if not folder_state["updating"]:
                folder_state["edited"] = True

        def on_suggestion_activated(_lb, row):
            name = getattr(row, "branch_name", None)
            if name:
                branch_entry.set_text(name)
                branch_entry.set_position(-1)
                sync_folder()

        branch_entry.connect("changed", on_branch_changed)
        folder_entry.connect("changed", on_folder_changed)
        suggestions_list.connect("row-activated", on_suggestion_activated)

        buttons = Gtk.Box(spacing=8, halign=Gtk.Align.END, margin_top=6)
        cancel_btn = Gtk.Button(label=tr("Annuler"))
        cancel_btn.connect("clicked", lambda *_: dialog.close())
        create_btn = Gtk.Button(label=tr("Créer"))
        create_btn.add_css_class("suggested-action")
        buttons.append(cancel_btn)
        buttons.append(create_btn)

        def submit(*_args):
            branch = branch_entry.get_text().strip()
            folder_raw = folder_entry.get_text().strip()
            if not branch or not folder_raw:
                return
            folder = os.path.expanduser(folder_raw)
            mode = mode_for(branch)
            dialog.close()

            def work():
                try:
                    return worktree_mod.add_worktree(repo.root, branch, folder, mode)
                except GitError as exc:
                    # Erreur reconnue : explication en clair, puis le message de git.
                    raise GitError(worktree_mod.error_body(str(exc))) from exc

            def on_done(_res):
                prefill = self.settings.get("worktree_prefill")
                if project in self.projects:
                    self.add_worktree_project(folder, main_repo=main_repo, prefill=prefill, activate=self.active is project)
                self.git_ctl.request(project, 0)
                self.toast(tr("Worktree créé : {path}", path=shorten_home(folder)))

            self.git_panel.run_git(tr("Nouveau worktree"), work, on_done=on_done, project=project)

        branch_entry.connect("activate", submit)
        folder_entry.connect("activate", submit)
        create_btn.connect("clicked", submit)

        # Ce qu'est un worktree, pour qui découvre Git.
        explain = Gtk.Label(label=tr("Un worktree est une deuxième copie du projet, sur une autre branche : tu y travailles (ou un agent) sans toucher à tes fichiers en cours."), wrap=True, xalign=0, max_width_chars=60)
        explain.add_css_class("dim-label")
        for widget in (explain, branch_label, branch_entry, suggestions_scroller, folder_label, folder_entry, buttons):
            box.append(widget)

        toolbar = Adw.ToolbarView()
        toolbar.add_top_bar(Adw.HeaderBar())
        toolbar.set_content(box)
        dialog.set_child(toolbar)
        rebuild_suggestions()

        dialog_closed = [False]
        dialog.connect("closed", lambda *_: dialog_closed.__setitem__(0, True))
        if initial_branches is None:
            def on_branches(loaded, error):
                if dialog_closed[0]:
                    return
                if error is None and loaded is not None:
                    branches[:] = sorted(loaded, key=lambda b: (b.remote, not b.current))
                    sync_folder()
                    rebuild_suggestions()

            run_async(repo.branches, on_branches)

        dialog.present(self)
        GLib.idle_add(lambda: (not dialog_closed[0] and branch_entry.grab_focus(), False)[1])

    def show_open_worktree(self):
        project, repo = self._active_git_repo()
        if project is None:
            return
        main_repo = project.worktree_of or os.path.realpath(repo.root)

        def done(worktrees, error):
            if self.active is not project:
                return
            if error is not None:
                self.show_error(tr("Ouvrir un worktree"), str(error))
                return
            open_paths = [p.path for p in self.projects]
            filtered = worktree_mod.filter_openable_worktrees(worktrees or [], main_repo, open_paths)
            entries = []
            for wt in filtered:
                if wt.branch:
                    label = f"⎇ {safe_text(wt.branch)}"
                elif wt.detached:
                    sha = (wt.head or "")[:7]
                    label = f"⎇ {tr('HEAD détachée · {sha}', sha=sha)}"
                else:
                    label = f"⎇ {os.path.basename(wt.path.rstrip(os.sep)) or wt.path}"
                meta = shorten_home(wt.path)
                if wt.prunable:
                    meta = f"{tr('(supprimé)')} {meta}"
                    cb = None
                else:
                    cb = lambda p=wt.path: self.add_worktree_project(p, main_repo=main_repo, prefill=None, activate=True)
                entries.append((label, meta, cb))
            CommandPalette(
                entries,
                title=tr("Ouvrir un worktree"),
                placeholder=tr("Filtrer les worktrees"),
                empty_label=tr("Aucun autre worktree"),
            ).present(self)

        run_async(lambda: worktree_mod.list_worktrees(repo.root), done)

    def ask_remove_worktree(self):
        project = self.active
        if project is None or not project.worktree_of:
            return
        main_repo = project.worktree_of
        branch = project.status.branch if project.status and project.status.branch else "HEAD"

        def do_git_remove():
            # Garder les terminaux ouverts jusqu'à la réussite de git worktree remove.
            if project not in self.projects:
                return
            main_proj = next((p for p in self.projects if p.path == main_repo), None)
            lock = main_proj.repo.lock if main_proj is not None else project.repo.lock
            self.git_panel._set_busy(1)

            def work():
                with lock:
                    return worktree_mod.remove_worktree(main_repo, project.path)

            def done(_res, error):
                self.git_panel._set_busy(-1)
                if error is not None:
                    self.show_error(tr("{op} : échec", op=tr("Suppression du worktree")), worktree_mod.error_body(str(error)))
                    self.git_ctl.request(project, 0)
                    return
                self._do_remove_project(project)
                if main_proj is not None and main_proj in self.projects:
                    self.git_ctl.request(main_proj, 0)
                self.toast(tr("Worktree supprimé : {name}", name=project.name))

            run_async(work, done)

        def after_first_confirm():
            view = self.views.get(project.path)
            running = view.running_processes() if view else []
            if running:
                names = ", ".join(sorted(set(running)))
                heading = tr("Fermer ce terminal ?") if len(running) == 1 else tr("Fermer cet onglet ?")
                body = (
                    tr("« {name} » est encore en cours d'exécution dans ce terminal.", name=running[0])
                    if len(running) == 1
                    else tr("Toujours en cours d'exécution : {list}.", list=names)
                )
                self.confirm(heading, body, tr("Fermer"), do_git_remove)
            else:
                do_git_remove()

        self.confirm(
            tr("Supprimer le worktree {name} ?", name=project.name),
            tr("Le dossier {path} sera effacé. La branche {branch} est conservée.", path=shorten_home(project.path), branch=display_ref(branch)),
            tr("Supprimer"),
            after_first_confirm,
        )

    def show_agent_history(self):
        if not self.settings.get("agents", True):
            return
        now = int(time.time())
        symbols = {
            "running": "⠹",
            "succeeded": "✓",
            "failed": "✗",
            "cancelled": "■",
            "interrupted": "?",
            "stale": "?",
        }
        entries = []
        if self.active is not None:
            for agent in agent_mod.history_agents(self.active.agents):
                sym = symbols.get(agent.state, "?")
                dur = agent_mod.format_duration(agent.duration_secs(now))
                meta = f"{agent.tool} · {dur}" if agent.tool else dur
                entries.append((f"{sym} {agent.name}", meta, lambda a=agent: self.open_agent(a)))
        CommandPalette(
            entries,
            title=tr("Agents — historique"),
            placeholder=tr("Filtrer l'historique des agents"),
            empty_label=tr("Aucun agent récent pour ce projet"),
        ).present(self)

    def show_agent_instructions(self):
        dialog = Adw.Dialog(title=tr("Instructions pour les IA"), content_width=640, content_height=460)
        box = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=12,
            margin_top=12,
            margin_bottom=12,
            margin_start=14,
            margin_end=14,
        )

        buf = Gtk.TextBuffer()
        buf.set_text(agent_mod.INSTRUCTIONS_TEXT)
        view = Gtk.TextView(
            buffer=buf,
            editable=False,
            monospace=True,
            wrap_mode=Gtk.WrapMode.WORD_CHAR,
            top_margin=8,
            bottom_margin=8,
            left_margin=10,
            right_margin=10,
        )
        view.add_css_class("diff-view")
        scroller = Gtk.ScrolledWindow(vexpand=True)
        scroller.set_child(view)
        box.append(scroller)

        copy_btn = Gtk.Button(label=tr("Copier"), halign=Gtk.Align.START)
        copy_btn.add_css_class("suggested-action")

        def on_copy(*_args):
            self.get_clipboard().set(agent_mod.INSTRUCTIONS_TEXT)
            self.toast(tr("Instructions copiées"))

        copy_btn.connect("clicked", on_copy)
        box.append(copy_btn)

        targets = agent_mod.existing_instruction_files()
        add_title = Gtk.Label(label=tr("Ajouter à…"), xalign=0)
        add_title.add_css_class("heading")
        box.append(add_title)

        if not targets:
            none_label = Gtk.Label(label=tr("Aucun fichier d'instructions existant détecté"), xalign=0)
            none_label.add_css_class("dim-label")
            box.append(none_label)
        else:
            for label, path in targets:
                shown = shorten_home(str(path))
                btn = Gtk.Button(label=f"{label} — {shown}", halign=Gtk.Align.START)

                def on_add(_b, target_path=path, display_path=shown):
                    def do_write():
                        try:
                            outcome = agent_mod.upsert_instructions(target_path)
                        except OSError as exc:
                            self.show_error(tr("Instructions pour les IA"), str(exc))
                            return
                        if outcome == "replaced":
                            self.toast(tr("Instructions mises à jour dans {path}", path=display_path))
                        else:
                            self.toast(tr("Instructions ajoutées à {path}", path=display_path))

                    self.confirm(
                        tr("Ajouter les instructions ?"),
                        tr("Ajouter ou mettre à jour le bloc sidetty dans « {path} ».", path=display_path),
                        tr("Ajouter"),
                        do_write,
                        destructive=False,
                    )

                btn.connect("clicked", on_add)
                box.append(btn)

        toolbar = Adw.ToolbarView()
        toolbar.add_top_bar(Adw.HeaderBar())
        toolbar.set_content(box)
        dialog.set_child(toolbar)
        dialog.present(self)

    def _zoom(self, direction):
        if direction == 0:
            self.zoom = 1.0
        else:
            current = min(range(len(ZOOM_STEPS)), key=lambda i: abs(ZOOM_STEPS[i] - self.zoom))
            self.zoom = ZOOM_STEPS[max(0, min(len(ZOOM_STEPS) - 1, current + direction))]
        for view in self.views.values():
            for terminal in view.terminals():
                terminal.set_font_scale(self.zoom)
        self.state.set("zoom", self.zoom)
        self.save_state()

    # -- sidetty lancé dans sidetty ----------------------------------------- #

    def handle_nested_request(self, dirs, conn):
        """sidetty-tui, lancé dans un de nos terminaux, allait ouvrir sa propre fenêtre : choix
        mémorisé (`nested_launch`), sinon une fenêtre de choix entre ce terminal et une nouvelle
        fenêtre. Le lanceur applique lui-même la réponse."""
        choice = nested.remembered(self.settings.get("nested_launch"))
        if choice is not None:
            nested.reply(conn, choice)
            return
        names = ", ".join(shorten_home(d) for d in dirs)
        dialog = Adw.AlertDialog(
            heading=tr("sidetty lancé dans sidetty"),
            body=tr("sidetty a été lancé dans un terminal de sidetty. Où l'ouvrir ?") + "\n" + names,
        )
        extra = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        remember = Gtk.CheckButton(label=tr("Mémoriser ce choix"))
        hint = Gtk.Label(label=tr("Modifiable ensuite dans config.toml : nested_launch"), xalign=0, wrap=True)
        hint.add_css_class("dim-label")
        hint.add_css_class("caption")
        extra.append(remember)
        extra.append(hint)
        dialog.set_extra_child(extra)
        dialog.add_response("cancel", tr("Annuler"))
        dialog.add_response("window", tr("Dans une nouvelle fenêtre"))
        dialog.add_response("here", tr("Dans ce terminal"))
        dialog.set_response_appearance("here", Adw.ResponseAppearance.SUGGESTED)
        dialog.set_default_response("here")
        dialog.set_close_response("cancel")
        dialog.connect("response", lambda _d, response: self._confirm_nested(conn, response, remember.get_active()))
        dialog.present(self)

    def _nested_ask_again(self):
        """Oublie le choix mémorisé : la question sera reposée au prochain lancement."""
        self.settings["nested_launch"] = "ask"
        try:
            set_config_values(CONFIG_DIR / "config.toml", [("nested_launch", '"ask"')])
        except (OSError, ValueError) as exc:
            self.toast(str(exc))
            return
        self.toast(tr("sidetty dans sidetty : la question sera posée à chaque fois"))

    def _confirm_nested(self, conn, choice, remember):
        if remember and choice in ("here", "window"):
            self.settings["nested_launch"] = choice
            try:
                set_config_values(CONFIG_DIR / "config.toml", [("nested_launch", f'"{choice}"')])
            except (OSError, ValueError) as exc:
                self.toast(str(exc))
        nested.reply(conn, choice)

    # -- mises à jour ------------------------------------------------------- #

    def _build_update_popup(self):
        """Bulle « nouvelle version » en bas à droite : texte, boutons, et × pour la fermer
        jusqu'au prochain lancement (la palette garde les commandes)."""
        popup = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8, halign=Gtk.Align.END, valign=Gtk.Align.END)
        popup.add_css_class("card")
        popup.add_css_class("update-popup")
        for side in ("start", "end", "top", "bottom"):
            getattr(popup, f"set_margin_{side}")(12)
        popup.set_visible(False)
        header = Gtk.Box(spacing=8)
        title = Gtk.Label(label=tr("Mise à jour"), xalign=0, hexpand=True)
        title.add_css_class("heading")
        close = Gtk.Button(icon_name="window-close-symbolic", tooltip_text=tr("Fermer"))
        close.add_css_class("flat")
        close.add_css_class("circular")
        close.connect("clicked", lambda *_: popup.set_visible(False))
        header.append(title)
        header.append(close)
        self._update_label = Gtk.Label(xalign=0, wrap=True, max_width_chars=48)
        buttons = Gtk.Box(spacing=6)
        self._update_install_button = Gtk.Button(label=tr("Installer"))
        self._update_install_button.add_css_class("suggested-action")
        self._update_install_button.connect("clicked", lambda *_: self._install_update())
        notes = Gtk.Button(label=tr("Nouveautés"))
        notes.connect("clicked", lambda *_: self._open_update_notes())
        skip = Gtk.Button(label=tr("Ignorer cette version"))
        skip.add_css_class("flat")
        skip.connect("clicked", lambda *_: self._skip_update())
        for button in (self._update_install_button, notes, skip):
            buttons.append(button)
        for widget in (header, self._update_label, buttons):
            widget.set_margin_start(12)
            widget.set_margin_end(12)
            popup.append(widget)
        header.set_margin_top(8)
        buttons.set_margin_bottom(12)
        return popup

    def _check_updates(self):
        """Montre la version connue (cache), puis, au plus une fois par jour, interroge GitHub
        hors du fil de l'interface."""
        from . import __version__

        if self._update_checking:
            return
        path = update_mod.cache_path(CONFIG_DIR)
        cache = update_mod.load_cache(path)
        found = update_mod.pending(cache, __version__)
        if found is not None:
            self._show_update(found)
        if not update_mod.due(cache, int(time.time())):
            return
        self._update_checking = True

        def done(release, error):
            self._update_checking = False
            cache = update_mod.load_cache(path)
            update_mod.record(cache, release if error is None else None, int(time.time()))
            update_mod.save_cache(path, cache)
            found = update_mod.pending(cache, __version__)
            if found is not None:
                self._show_update(found)

        run_async(lambda: update_mod.fetch(__version__), done)

    def _show_update(self, release):
        from . import __version__

        if self._update_release == tuple(release):
            return
        self._update_release = tuple(release)
        self._update_label.set_label(
            tr("sidetty {version} est disponible (version actuelle : {current}).", version=release[0], current=__version__)
        )
        self._update_install_button.set_visible(self._update_command() is not None)
        self.update_popup.set_visible(True)

    def _update_command(self):
        return update_mod.install_command(os.path.dirname(os.path.abspath(__file__)))

    def _open_update_notes(self):
        if self._update_release is not None:
            Gtk.UriLauncher.new(self._update_release[1]).launch(self, None, None, None)

    def _skip_update(self):
        if self._update_release is None:
            return
        version = self._update_release[0]
        path = update_mod.cache_path(CONFIG_DIR)
        cache = update_mod.load_cache(path)
        cache["skipped"] = version
        update_mod.save_cache(path, cache)
        self._update_release = None
        self.update_popup.set_visible(False)
        self.toast(tr("Version {version} ignorée", version=version))

    def _install_update(self):
        if self._update_release is None:
            return
        version = self._update_release[0]
        cmd = self._update_command()
        if cmd is None:
            self._open_update_notes()
            return
        view = self.current_view()
        if self.active is None or view is None:
            self.toast(tr("Pour mettre à jour sidetty, lance dans un terminal : {cmd}", cmd=cmd))
            return
        view.new_tab(
            view.project_dir(), save=False, initial_input=cmd, custom_name=tr("Mettre à jour sidetty {version}", version=version)
        )
        self.update_popup.set_visible(False)
        self.toast(tr("Appuie sur Entrée dans ce terminal pour installer la mise à jour, puis redémarre sidetty."))

    # -- dialogues et notifications ---------------------------------------- #

    def toast(self, message, timeout=3):
        toast = Adw.Toast(title=message, timeout=timeout)
        toast.set_use_markup(False)
        self.toast_overlay.add_toast(toast)

    def show_error(self, title, details):
        first_line = details.strip().splitlines()[0] if details.strip() else ""
        toast = Adw.Toast(title=f"{title}{' — ' + first_line if first_line else ''}", timeout=7)
        toast.set_use_markup(False)
        toast.set_button_label(tr("Détails"))
        toast.connect("button-clicked", lambda *_: self._error_dialog(title, details))
        self.toast_overlay.add_toast(toast)

    def _error_dialog(self, title, details):
        dialog = Adw.AlertDialog(heading=title)
        label = Gtk.Label(label=details, selectable=True, wrap=True, xalign=0)
        label.add_css_class("monospace")
        scroller = Gtk.ScrolledWindow(propagate_natural_height=True, max_content_height=320, min_content_width=420)
        scroller.set_child(label)
        dialog.set_extra_child(scroller)
        dialog.add_response("close", tr("Fermer"))
        dialog.present(self)

    def confirm(self, heading, body, accept_label, on_accept, on_cancel=None, destructive=True):
        dialog = Adw.AlertDialog(heading=heading, body=body)
        dialog.add_response("cancel", tr("Annuler"))
        dialog.add_response("accept", accept_label)
        dialog.set_response_appearance(
            "accept", Adw.ResponseAppearance.DESTRUCTIVE if destructive else Adw.ResponseAppearance.SUGGESTED
        )
        dialog.set_default_response("cancel" if destructive else "accept")
        dialog.set_close_response("cancel")

        def on_response(_dialog, response):
            if response == "accept":
                on_accept()
            elif on_cancel is not None:
                on_cancel()

        dialog.connect("response", on_response)
        dialog.present(self)

    def _show_shortcuts(self):
        if not hasattr(Adw, "ShortcutsDialog"):  # libadwaita < 1.8 : la palette liste aussi les raccourcis
            self.show_palette()
            return
        dialog = Adw.ShortcutsDialog()
        sections = {
            tr("Partout (mêmes touches que la version terminal)"): [
                (tr("Palette de commandes"), "<Ctrl>space <Alt><Shift>x"),
                (tr("Diviser à droite / en bas"), "<Alt><Shift>d <Alt><Shift>e"),
                (tr("Nouvel onglet / fermer le panneau"), "<Alt><Shift>t <Alt><Shift>w"),
                (tr("Plein écran du panneau"), "<Alt><Shift>z"),
                (tr("Aller au panneau voisin"), "<Alt><Shift>Left <Alt><Shift>Right"),
                (tr("Onglet suivant / précédent"), "<Alt><Shift>n <Alt><Shift>p"),
                (tr("Remonter / redescendre dans l'historique"), "<Shift>Page_Up <Shift>Page_Down <Shift>Home <Shift>End"),
                (tr("Rechercher dans l'historique"), "<Alt><Shift>s"),
                (tr("Projet suivant / précédent"), "<Alt><Shift>Page_Down <Alt><Shift>Page_Up"),
                (tr("Agrandir / réduire le panneau Projets"), "<Alt><Shift>j <Alt><Shift>k"),
                (tr("Ajouter un projet"), "<Alt><Shift>o"),
                (tr("Carré des agents (ou historique)"), "<Alt><Shift>a"),
                (tr("Panneau git / message de commit"), "<Alt><Shift>g <Alt><Shift>c"),
                (tr("Fichiers du projet · ouvrir un fichier · rechercher"), "<Alt><Shift>f <Alt><Shift>l <Alt><Shift>m"),
                (tr("Barre latérale / actualiser git"), "<Alt><Shift>b <Alt><Shift>r"),
                (tr("Aide / quitter"), "<Alt><Shift>h <Alt><Shift>q"),
                (tr("Étiqueter les liens, chemins et commits"), "<Alt><Shift>u"),
            ],
            tr("Onglet d'agent"): [
                (tr("Déplier ou replier la consigne"), "e"),
                (tr("Mode compact (masquer les résultats d'outils)"), "c"),
                (tr("Repère suivant / précédent"), "n <Shift>n"),
                (tr("Arrêter l'agent"), "x"),
            ],
            tr("Version graphique uniquement"): [
                (tr("Les mêmes actions avec Ctrl+Maj (T, W, D, E, Z, O, B, G, R)"), "<Ctrl><Shift>d"),
                (tr("Palette de commandes"), "<Ctrl><Shift>p"),
                (tr("Valider le commit (dans le message)"), "<Ctrl>Return"),
                (tr("Copier / coller"), "<Ctrl><Shift>c <Ctrl><Shift>v"),
                (tr("Agrandir / réduire / taille normale du texte"), "<Ctrl>plus <Ctrl>minus <Ctrl>0"),
                (tr("Ouvrir un lien"), tr("Ctrl + clic")),
            ],
        }
        for title, items in sections.items():
            section = Adw.ShortcutsSection(title=title)
            for label, accel in items:
                section.add(Adw.ShortcutsItem(title=label, accelerator=accel))
            dialog.add(section)
        dialog.present(self)

    def _show_about(self):
        from . import __version__

        dialog = Adw.AboutDialog(
            application_name="Sidetty",
            application_icon=self.app.get_application_id(),
            version=__version__,
            comments=tr("Un terminal léger avec tes projets et leur arbre git à côté."),
        )
        dialog.present(self)

    # -- fermeture et état --------------------------------------------------- #

    def save_state(self):
        st = self.state
        st.set("projects", [p.path for p in self.projects])
        st.set("active_project", self.active.path if self.active else None)
        if not self.is_maximized():
            width, height = self.get_default_size()
            if width > 0 and height > 0:
                st.set("window_size", [width, height])
        st.set("maximized", self.is_maximized())
        st.set("terminal_theme", self.theme_id)
        st.set("sidebar_collapsed", self._sidebar_collapsed)
        if not self._sidebar_collapsed and self.paned.get_position() >= 200:
            self._expanded_sidebar_width = self.paned.get_position()
        st.set("sidebar_width", int(self._expanded_sidebar_width))
        st.set("projects_height", self.projects_panel.preferred_height())
        st.set("collapsed_cards", serialize_collapsed_cards(self._collapsed_cards))
        graph_split = self.git_panel.graph_split_position()
        if graph_split > 0:
            st.set("graph_split", int(graph_split))
        if self.preview_panel.get_visible():
            total = self.workspace_paned.get_width()
            pos = self.workspace_paned.get_position()
            if total > 0 and 0 < pos < total:
                self._viewer_width = max(240, total - pos)
        if self._viewer_width:
            st.set("viewer_width", int(self._viewer_width))
        raw_sessions = st.get("sessions")
        sessions = dict(raw_sessions) if isinstance(raw_sessions, dict) else {}
        for project in self.projects:
            view = self.views.get(project.path)
            if view is None:
                continue
            snap = view.snapshot_session()
            if snap["tabs"]:
                sessions[project.path] = snap
            else:
                sessions.pop(project.path, None)
        st.set("sessions", sessions)
        st.save()

    def _on_close_request(self, *_args):
        if self._closing:
            return False
        self._exit_pane_mode()
        running = []
        for project in self.projects:
            view = self.views.get(project.path)
            if view is not None:
                running += [f"{name} ({project.name})" for name in view.running_processes()]
        self.save_state()
        if not running:
            self._shutdown()
            return False

        def accept():
            self.save_state()
            self._shutdown()
            self._closing = True
            self.close()

        self.confirm(
            tr("Quitter Sidetty ?"),
            tr("Toujours en cours d'exécution : {list}.", list=", ".join(running)),
            tr("Quitter"),
            accept,
        )
        return True

    def _shutdown(self):
        for project in self.projects:
            self._withdraw_alert(project)
        self.cancel_hints()
        if self._project_popover is not None:
            self._project_popover.unparent()
            self._project_popover = None
        self.agents_ctl.stop()
        self.git_ctl.stop()
        Adw.StyleManager.get_default().disconnect(self._theme_handler)
        for source in self._sources:
            GLib.source_remove(source)
        self._sources.clear()
        for view in self.views.values():
            view.terminate_all()
