"""Application GTK : instance unique, styles, icônes, raccourcis clavier."""

import os

from gi.repository import Adw, Gdk, Gio, GLib, Gtk

from . import i18n
from .config import APP_ID, DATA_DIR, State, load_settings
from .window import SidettyWindow

# Mêmes lettres que la version terminal : Alt+Maj partout, Ctrl+Maj en plus ici
# (Ptyxis et les autres terminaux gardent Ctrl+Maj pour eux, pas une fenêtre à nous).
ACCELS = {
    "win.palette": ["<Ctrl>space", "<Ctrl><Shift>p"],
    "win.new-tab": ["<Ctrl><Shift>t", "<Alt><Shift>t"],
    "win.close-pane": ["<Ctrl><Shift>w", "<Alt><Shift>w"],
    "win.split-right": ["<Ctrl><Shift>d", "<Alt><Shift>d"],
    "win.split-down": ["<Ctrl><Shift>e", "<Alt><Shift>e"],
    "win.zoom-pane": ["<Ctrl><Shift>z", "<Alt><Shift>z"],
    "win.next-tab": ["<Alt><Shift>n"],
    "win.prev-tab": ["<Alt><Shift>p"],
    "win.add-project": ["<Ctrl><Shift>o", "<Alt><Shift>o"],
    "win.toggle-sidebar": ["<Ctrl><Shift>b", "<Alt><Shift>b"],
    "win.agents": ["<Alt><Shift>a"],
    "win.git-panel": ["<Ctrl><Shift>g", "<Alt><Shift>g"],
    "win.files-tree": ["<Alt><Shift>f"],
    "win.focus-commit": ["<Alt><Shift>c"],
    "win.refresh-git": ["<Ctrl><Shift>r", "<Alt><Shift>r"],
    "win.zoom-in": ["<Ctrl>plus", "<Ctrl>equal", "<Ctrl>KP_Add"],
    "win.zoom-out": ["<Ctrl>minus", "<Ctrl>KP_Subtract"],
    "win.zoom-reset": ["<Ctrl>0", "<Ctrl>KP_0", "<Ctrl>agrave"],
    "win.next-project": ["<Alt><Shift>Page_Down", "<Ctrl><Alt>Page_Down"],
    "win.prev-project": ["<Alt><Shift>Page_Up", "<Ctrl><Alt>Page_Up"],
    "win.focus-left": ["<Alt><Shift>Left"],
    "win.focus-right": ["<Alt><Shift>Right"],
    "win.focus-up": ["<Alt><Shift>Up"],
    "win.focus-down": ["<Alt><Shift>Down"],
    "win.shortcuts": ["<Alt><Shift>h", "<Ctrl>question"],
    "app.quit": ["<Ctrl><Shift>q", "<Alt><Shift>q"],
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

    def do_activate(self):
        window = self.get_active_window() or SidettyWindow(self)
        window.present()

    def do_open(self, files, _n_files, _hint):
        self.activate()
        window = self.get_active_window()
        for file in files:
            path = file.get_path()
            if path and os.path.isdir(path):
                window.add_project(path, activate=True)

    def _on_activate_project(self, _action, param):
        self.activate()
        window = self.get_active_window()
        path = param.get_string()
        project = next((p for p in window.projects if p.path == path), None)
        if project is not None:
            window.activate_project(project)

    def _quit(self):
        window = self.get_active_window()
        if window is not None:
            window.close()
        else:
            self.quit()
