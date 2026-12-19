"""Application GTK : instance unique, styles, icônes, raccourcis clavier."""

import os

from gi.repository import Adw, Gdk, Gio, GLib, Gtk

from .config import first_run
from . import i18n
from .launch import nested
from .config import APP_ID, DATA_DIR, State, load_settings
from .ui.dialogs.setup_window import SetupWindow
from .window import SidettyWindow

# Mêmes lettres que la version terminal : Alt+Maj partout, Ctrl+Maj en plus ici
# (Ptyxis et les autres terminaux gardent Ctrl+Maj pour eux, pas une fenêtre à nous).
ACCELS = {
    "win.palette": ["<Ctrl>space", "<Ctrl><Shift>p", "<Alt><Shift>x"],
    "win.new-tab": ["<Alt><Shift>t", "<Ctrl><Shift>t"],
    "win.close-pane": ["<Alt><Shift>w", "<Ctrl><Shift>w"],
    "win.split-right": ["<Alt><Shift>d", "<Ctrl><Shift>d"],
    "win.split-down": ["<Alt><Shift>e", "<Ctrl><Shift>e"],
    "win.zoom-pane": ["<Alt><Shift>z", "<Ctrl><Shift>z"],
    "win.next-tab": ["<Alt><Shift>n"],
    "win.prev-tab": ["<Alt><Shift>p"],
    "win.search-terminal": ["<Alt><Shift>s"],
    "win.add-project": ["<Alt><Shift>o", "<Ctrl><Shift>o"],
    "win.toggle-sidebar": ["<Alt><Shift>b", "<Ctrl><Shift>b"],
    "win.agents": ["<Alt><Shift>a"],
    "win.git-panel": ["<Alt><Shift>g", "<Ctrl><Shift>g"],
    "win.files-tree": ["<Alt><Shift>f"],
    "win.quick-open": ["<Alt><Shift>l"],
    "win.search-project": ["<Alt><Shift>m"],
    # Alt+Maj+C et Alt+Maj+U sont gérés dans SidettyWindow pour être laissés à Helix au premier plan.
    "win.refresh-git": ["<Alt><Shift>r", "<Ctrl><Shift>r"],
    "win.zoom-in": ["<Ctrl>plus", "<Ctrl>equal", "<Ctrl>KP_Add"],
    "win.zoom-out": ["<Ctrl>minus", "<Ctrl>KP_Subtract"],
    "win.zoom-reset": ["<Ctrl>0", "<Ctrl>KP_0", "<Ctrl>agrave"],
    "win.projects-bigger": ["<Alt><Shift>j"],
    "win.projects-smaller": ["<Alt><Shift>k"],
    "win.next-project": ["<Alt><Shift>Page_Down", "<Ctrl><Alt>Page_Down"],
    "win.prev-project": ["<Alt><Shift>Page_Up", "<Ctrl><Alt>Page_Up"],
    "win.focus-left": ["<Alt><Shift>Left"],
    "win.focus-right": ["<Alt><Shift>Right"],
    "win.focus-up": ["<Alt><Shift>Up"],
    "win.focus-down": ["<Alt><Shift>Down"],
    "win.shortcuts": ["<Alt><Shift>h", "<Ctrl>question"],
    "app.quit": ["<Alt><Shift>q", "<Ctrl><Shift>q"],
}


class SidettyApp(Adw.Application):
    def __init__(self):
        flags = Gio.ApplicationFlags.HANDLES_OPEN
        if os.environ.get("SIDETTY_DEV"):
            flags |= Gio.ApplicationFlags.NON_UNIQUE
        super().__init__(application_id=APP_ID, flags=flags)
        GLib.set_application_name("Sidetty")
        GLib.set_prgname("sidetty")
        i18n.init()
        self.settings = load_settings()
        i18n.init(self.settings.get("language"))
        self.state = State()
        self._main_window = None
        self._setup_window = None
        self._pending_open_paths = []
        self._nested_server = None

    def do_startup(self):
        Adw.Application.do_startup(self)
        display = Gdk.Display.get_default()
        Gtk.IconTheme.get_for_display(display).add_search_path(str(DATA_DIR / "icons"))
        provider = Gtk.CssProvider()
        provider.load_from_path(str(DATA_DIR / "style.css"))
        Gtk.StyleContext.add_provider_for_display(display, provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)

        scheme = {
            "dark": Adw.ColorScheme.FORCE_DARK,
            "light": Adw.ColorScheme.FORCE_LIGHT,
        }.get(str(self.settings.get("theme", "system")).lower(), Adw.ColorScheme.DEFAULT)
        Adw.StyleManager.get_default().set_color_scheme(scheme)

        quit_action = Gio.SimpleAction.new("quit", None)
        quit_action.connect("activate", lambda *_: self._quit())
        self.add_action(quit_action)
        activate_project = Gio.SimpleAction.new("activate-project", GLib.VariantType.new("s"))
        activate_project.connect("activate", self._on_activate_project)
        self.add_action(activate_project)

        for action, accels in ACCELS.items():
            self.set_accels_for_action(action, accels)

        # sidetty-tui lancé depuis un de nos terminaux : il nous demande s'il doit y tourner
        # ou ouvrir sa propre fenêtre.
        self._nested_server = nested.Server(lambda dirs, conn: GLib.idle_add(self._on_nested_request, dirs, conn))
        nested.HOST_SOCKET = self._nested_server.path

    def do_shutdown(self):
        if self._nested_server is not None:
            self._nested_server.close()
        Adw.Application.do_shutdown(self)

    def _on_nested_request(self, dirs, conn):
        if self._main_window is None:
            # Pas de fenêtre principale (assistant ouvert) : le lanceur fait comme d'habitude.
            nested.reply(conn, "window")
            return False
        self._main_window.handle_nested_request(dirs, conn)
        return False

    def do_activate(self):
        if self._main_window is not None:
            self._main_window.present()
            return
        if self._setup_window is not None:
            self._setup_window.present()
            return
        if first_run.should_run_setup(bool(self.state.get("setup_done", False))):
            self._setup_window = SetupWindow(self, first_run_mode=True, on_done=self._on_first_run_done)
            self._setup_window.present()
            return
        self._open_main_window()

    def _open_main_window(self, errors=()):
        window = SidettyWindow(self)
        self._main_window = window
        window.connect("destroy", self._on_main_window_destroyed)
        for path in self._pending_open_paths:
            if os.path.isdir(path):
                window.add_project(path, activate=True)
        self._pending_open_paths.clear()
        window.present()
        for title, details in errors:
            window.show_error(title, details)

    def _on_first_run_done(self, *, skipped, outcome, lang_changed, errors):
        # Construire la fenêtre principale d'abord, puis laisser l'assistant se fermer
        # (sinon GTK termine l'application quand sa dernière fenêtre se ferme).
        self._setup_window = None
        self._open_main_window(errors=errors)
        if outcome is not None and outcome.install_helix and self._main_window is not None:
            window = self._main_window
            # Laisse le projet actif ouvrir son premier terminal avant d'ajouter l'onglet.
            GLib.timeout_add(300, lambda: (window.open_helix_install(), False)[1])

    def _on_main_window_destroyed(self, *_args):
        self._main_window = None

    def do_open(self, files, _n_files, _hint):
        paths = [p for f in files if (p := f.get_path()) and os.path.isdir(p)]
        self.activate()
        if self._main_window is not None:
            for path in paths:
                self._main_window.add_project(path, activate=True)
        else:
            self._pending_open_paths.extend(paths)

    def _on_activate_project(self, _action, param):
        self.activate()
        window = self._main_window
        if window is None:
            return
        path = param.get_string()
        project = next((p for p in window.projects if p.path == path), None)
        if project is not None:
            window.activate_project(project)

    def _quit(self):
        if self._main_window is not None:
            self._main_window.close()
        elif self._setup_window is not None:
            self._setup_window.force_close()
            self._setup_window = None
        else:
            self.quit()
