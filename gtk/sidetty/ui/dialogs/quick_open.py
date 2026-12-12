"""Ouverture rapide de fichier (Alt+Maj+L) avec correspondance approximative."""

from gi.repository import Adw, Gdk, GLib, Gtk, Pango

from ... import files as files_mod
from ...files import fuzzy
from ...i18n import tr
from ...util import safe_text

DEBOUNCE_MS = 80


class QuickOpenRow(Gtk.ListBoxRow):
    __gtype_name__ = "SidettyQuickOpenRow"

    def __init__(self, rel_path: str, status: tuple[str, str] | None):
        super().__init__()
        self.rel_path = rel_path
        slash = rel_path.rfind("/")
        if slash == -1:
            directory, filename = "", rel_path
        else:
            directory, filename = rel_path[:slash], rel_path[slash + 1 :]

        box = Gtk.Box(spacing=10, margin_start=10, margin_end=10, margin_top=5, margin_bottom=5)
        name_lbl = Gtk.Label(
            label=safe_text(filename),
            xalign=0,
            hexpand=not bool(directory),
            ellipsize=Pango.EllipsizeMode.END,
        )
        name_lbl.add_css_class("quick-open-name")
        box.append(name_lbl)

        if directory:
            dir_lbl = Gtk.Label(
                label=safe_text(directory),
                xalign=0,
                hexpand=True,
                ellipsize=Pango.EllipsizeMode.START,
            )
            dir_lbl.add_css_class("dim-label")
            dir_lbl.add_css_class("caption")
            box.append(dir_lbl)

        if status is not None:
            code, group = status
            badge = Gtk.Label(label=code, xalign=1)
            badge.add_css_class("status-code")
            badge.add_css_class("status-conflict" if group == "conflict" else f"status-{code}")
            box.append(badge)

        self.set_tooltip_text(safe_text(rel_path))
        self.set_child(box)


class QuickOpenDialog(Adw.Dialog):
    """Boîte dédiée à l'ouverture rapide : calcule au plus 200 résultats et reconstruit la liste."""

    __gtype_name__ = "SidettyQuickOpenDialog"

    def __init__(self, window, project):
        super().__init__(title=tr("Ouvrir un fichier"), content_width=640, content_height=540)
        self.window = window
        self.project = project
        self._files: list[str] | None = project.project_files
        self._file_status: dict[str, tuple[str, str]] = (
            files_mod.git_status_maps(project.path, project.repo.root, project.status)[0]
            if (project.repo.is_repo and project.status is not None)
            else {}
        )
        self._debounce_id: int | None = None
        self._closed = False

        self.search = Gtk.SearchEntry(placeholder_text=tr("Nom ou chemin du fichier (:ligne)…"), hexpand=True)
        self.search.connect("search-changed", self._on_search_changed)
        self.search.connect("stop-search", lambda *_: self.close())

        self.list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.BROWSE)
        self.list.add_css_class("navigation-sidebar")
        self.list.connect("row-activated", self._on_row_activated)

        scroller = Gtk.ScrolledWindow(vexpand=True, hscrollbar_policy=Gtk.PolicyType.NEVER)
        scroller.set_child(self.list)

        if window.settings.get("path_links", "preview") == "editor":
            hint_text = tr("Entrée éditeur · Alt+Entrée aperçu · Échap fermer")
        else:
            hint_text = tr("Entrée aperçu · Alt+Entrée éditeur · Échap fermer")
        hint = Gtk.Label(label=hint_text, xalign=0)
        hint.add_css_class("dim-label")
        hint.add_css_class("caption")

        box = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=8,
            margin_top=8,
            margin_bottom=8,
            margin_start=10,
            margin_end=10,
        )
        box.append(self.search)
        box.append(scroller)
        box.append(hint)

        toolbar = Adw.ToolbarView()
        toolbar.add_top_bar(Adw.HeaderBar())
        toolbar.set_content(box)
        self.set_child(toolbar)

        keys = Gtk.EventControllerKey()
        keys.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        keys.connect("key-pressed", self._on_key)
        self.add_controller(keys)
        self.connect("closed", self._on_closed)
        self.set_focus(self.search)

        if self._files is None:
            self._set_placeholder(tr("Chargement…"))
            window.load_project_files(project, self._on_files_loaded)
        else:
            self._rebuild()

    def _set_placeholder(self, text: str):
        lbl = Gtk.Label(label=text, margin_top=16, margin_bottom=16)
        lbl.add_css_class("dim-label")
        self.list.set_placeholder(lbl)

    def _clear_list(self):
        child = self.list.get_first_child()
        while child is not None:
            nxt = child.get_next_sibling()
            self.list.remove(child)
            child = nxt

    def _rows(self) -> list[QuickOpenRow]:
        rows: list[QuickOpenRow] = []
        child = self.list.get_first_child()
        while child is not None:
            if isinstance(child, QuickOpenRow):
                rows.append(child)
            child = child.get_next_sibling()
        return rows

    def _on_files_loaded(self, files: list[str]):
        if self._closed:
            return
        self._files = files
        self._rebuild()

    def _on_search_changed(self, *_args):
        if self._debounce_id is not None:
            GLib.source_remove(self._debounce_id)
        self._debounce_id = GLib.timeout_add(DEBOUNCE_MS, self._on_debounce)

    def _on_debounce(self) -> bool:
        self._debounce_id = None
        if not self._closed:
            self._rebuild()
        return False

    def _flush_debounce(self):
        if self._debounce_id is not None:
            GLib.source_remove(self._debounce_id)
            self._debounce_id = None
            self._rebuild()

    def _rebuild(self):
        self._clear_list()
        if self._files is None:
            self._set_placeholder(tr("Chargement…"))
            return
        indices = fuzzy.rank(self.search.get_text(), self._files, fuzzy.MAX_RESULTS)
        if not indices:
            self._set_placeholder(tr("Aucun fichier ne correspond"))
            return
        for idx in indices:
            rel_path = self._files[idx]
            self.list.append(QuickOpenRow(rel_path, self._file_status.get(rel_path)))
        first = self.list.get_first_child()
        if isinstance(first, QuickOpenRow):
            self.list.select_row(first)

    def _move(self, step: int):
        rows = self._rows()
        if not rows:
            return
        current = self.list.get_selected_row()
        index = rows.index(current) if current in rows else -1
        target = rows[max(0, min(len(rows) - 1, index + step))]
        self.list.select_row(target)
        target.grab_focus()
        pos = self.search.get_position()
        self.search.grab_focus()
        self.search.select_region(pos, pos)

    def _on_key(self, _controller, keyval, _keycode, state) -> bool:
        if keyval == Gdk.KEY_Escape:
            self.close()
            return True
        if keyval in (Gdk.KEY_Return, Gdk.KEY_KP_Enter):
            self._flush_debounce()
            alt = bool(state & Gdk.ModifierType.ALT_MASK)
            row = self.list.get_selected_row()
            if not isinstance(row, QuickOpenRow):
                rows = self._rows()
                row = rows[0] if rows else None
            if isinstance(row, QuickOpenRow):
                self._open(row, alt=alt)
            return True
        if keyval in (Gdk.KEY_Down, Gdk.KEY_KP_Down):
            self._move(1)
            return True
        if keyval in (Gdk.KEY_Up, Gdk.KEY_KP_Up):
            self._move(-1)
            return True
        if keyval == Gdk.KEY_Page_Down:
            self._move(10)
            return True
        if keyval == Gdk.KEY_Page_Up:
            self._move(-10)
            return True
        return False

    def _on_row_activated(self, _listbox, row):
        if isinstance(row, QuickOpenRow):
            self._open(row, alt=False)

    def _open(self, row: QuickOpenRow, *, alt: bool):
        _, line = fuzzy.parse_query(self.search.get_text())
        rel_path = row.rel_path
        self.close()
        GLib.idle_add(lambda: (self.window.open_project_file(rel_path, line=line, col=None, alt=alt), False)[1])

    def _on_closed(self, *_args):
        self._closed = True
        if self._debounce_id is not None:
            GLib.source_remove(self._debounce_id)
            self._debounce_id = None
