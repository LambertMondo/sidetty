"""Recherche dans le contenu du projet (Alt+Maj+M) via `rg` ou `git grep`."""

import threading

from gi.repository import Adw, Gdk, GLib, Gtk, Pango

from ...files import search as search_mod
from ...i18n import tr, tr_n
from ...util import run_async, safe_text

DEBOUNCE_MS = 250
MIN_CHARS = 2


class SearchResultRow(Gtk.ListBoxRow):
    __gtype_name__ = "SidettySearchResultRow"

    def __init__(self, match: search_mod.Match, show_path: bool, pattern: str, regex: bool):
        super().__init__()
        self.match = match
        box = Gtk.Box(spacing=10, margin_start=10, margin_end=10, margin_top=4, margin_bottom=4)

        loc_box = Gtk.Box(spacing=0)
        if show_path:
            path_lbl = Gtk.Label(label=safe_text(match.path), xalign=0, ellipsize=Pango.EllipsizeMode.START)
            path_lbl.set_max_width_chars(42)
            path_lbl.add_css_class("search-path")
            loc_box.append(path_lbl)
            line_lbl = Gtk.Label(label=f":{match.line}", xalign=0)
        else:
            line_lbl = Gtk.Label(label=f"  :{match.line}", xalign=0)
        line_lbl.add_css_class("dim-label")
        line_lbl.add_css_class("monospace")
        loc_box.append(line_lbl)
        box.append(loc_box)

        snippet, ranges = search_mod.display_snippet(match, pattern, regex)
        snip_lbl = Gtk.Label(xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        snip_lbl.add_css_class("monospace")
        snip_lbl.add_css_class("search-snippet")
        snip_lbl.set_markup(search_mod.markup_snippet(safe_text(snippet), ranges))
        box.append(snip_lbl)

        self.set_tooltip_text(f"{safe_text(match.path)}:{match.line}")
        self.set_child(box)


class ProjectSearchDialog(Adw.Dialog):
    """Boîte de recherche dans le projet : texte littéral ou regex (Ctrl+R), hors du fil GTK."""

    __gtype_name__ = "SidettyProjectSearchDialog"

    def __init__(self, window, project):
        super().__init__(title=f"{tr('Rechercher')} — {tr('Texte')}", content_width=760, content_height=580)
        self.window = window
        self.project = project
        self._engine = search_mod.engine(search_mod.rg_available(), project.repo.is_repo)
        self._regex = False
        self._debounce_id: int | None = None
        self._cancel: threading.Event | None = None
        self._search_id = 0
        self._closed = False

        box = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=8,
            margin_top=8,
            margin_bottom=8,
            margin_start=10,
            margin_end=10,
        )

        if self._engine is None:
            msg = Gtk.Label(
                label=tr("Installe ripgrep (rg) pour chercher hors d'un dépôt Git"),
                wrap=True,
                xalign=0.5,
                vexpand=True,
                valign=Gtk.Align.CENTER,
            )
            msg.add_css_class("search-warning")
            box.append(msg)
            self.search = None
            self.regex_btn = None
            self.status_label = None
            self.list = None
        else:
            top_row = Gtk.Box(spacing=6)
            self.search = Gtk.SearchEntry(placeholder_text=tr("Texte à chercher dans tous les fichiers du projet (2 caractères au moins)"), hexpand=True)
            self.search.connect("search-changed", self._on_search_changed)
            self.search.connect("stop-search", lambda *_: self.close())
            top_row.append(self.search)

            self.regex_btn = Gtk.ToggleButton(label=".*")
            self.regex_btn.add_css_class("monospace")
            self.regex_btn.set_tooltip_text(f"{tr('Expression régulière')} (Ctrl+R)")
            self.regex_btn.connect("toggled", self._on_regex_toggled)
            top_row.append(self.regex_btn)
            box.append(top_row)

            self.status_label = Gtk.Label(label="", xalign=0, ellipsize=Pango.EllipsizeMode.END)
            self.status_label.add_css_class("caption")
            self.status_label.add_css_class("dim-label")
            box.append(self.status_label)

            self.list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.BROWSE)
            self.list.add_css_class("navigation-sidebar")
            self.list.connect("row-activated", self._on_row_activated)

            scroller = Gtk.ScrolledWindow(vexpand=True, hscrollbar_policy=Gtk.PolicyType.NEVER)
            scroller.set_child(self.list)
            box.append(scroller)

            if window.settings.get("path_links", "preview") == "editor":
                hint_text = tr("Entrée éditeur · Alt+Entrée aperçu · Ctrl+R regex · Échap fermer")
            else:
                hint_text = tr("Entrée aperçu · Alt+Entrée éditeur · Ctrl+R regex · Échap fermer")
            hint = Gtk.Label(label=hint_text, xalign=0)
            hint.add_css_class("dim-label")
            hint.add_css_class("caption")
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
        if self.search is not None:
            self.set_focus(self.search)

    def _update_title(self):
        mode = tr("Expression régulière") if self._regex else tr("Texte")
        self.set_title(f"{tr('Rechercher')} — {mode}")

    def _set_status(self, text: str, kind: str = "dim"):
        if self.status_label is None:
            return
        for cls in ("dim-label", "search-error", "search-warning"):
            self.status_label.remove_css_class(cls)
        if kind == "error":
            self.status_label.add_css_class("search-error")
        elif kind == "warning":
            self.status_label.add_css_class("search-warning")
        else:
            self.status_label.add_css_class("dim-label")
        self.status_label.set_label(text)

    def _clear_list(self):
        if self.list is None:
            return
        child = self.list.get_first_child()
        while child is not None:
            nxt = child.get_next_sibling()
            self.list.remove(child)
            child = nxt

    def _rows(self) -> list[SearchResultRow]:
        if self.list is None:
            return []
        rows: list[SearchResultRow] = []
        child = self.list.get_first_child()
        while child is not None:
            if isinstance(child, SearchResultRow):
                rows.append(child)
            child = child.get_next_sibling()
        return rows

    def _cancel_inflight(self):
        if self._debounce_id is not None:
            GLib.source_remove(self._debounce_id)
            self._debounce_id = None
        if self._cancel is not None:
            self._cancel.set()
            self._cancel = None

    def _focus_search(self):
        if self.search is not None:
            pos = self.search.get_position()
            self.search.grab_focus()
            self.search.select_region(pos, pos)

    def _on_regex_toggled(self, button):
        self._regex = button.get_active()
        self._update_title()
        self._schedule_search()
        self._focus_search()

    def _on_search_changed(self, *_args):
        self._schedule_search()

    def _schedule_search(self):
        if self._engine is None or self.search is None:
            return
        self._cancel_inflight()
        self._search_id += 1
        query = self.search.get_text()
        if len(query) < MIN_CHARS:
            self._clear_list()
            self._set_status("")
            return
        self._set_status(tr("Chargement…"))
        self._debounce_id = GLib.timeout_add(DEBOUNCE_MS, self._start_search)

    def _start_search(self) -> bool:
        self._debounce_id = None
        if self._closed or self._engine is None or self.search is None:
            return False
        query = self.search.get_text()
        if len(query) < MIN_CHARS:
            return False
        if self._cancel is not None:
            self._cancel.set()
        self._search_id += 1
        sid = self._search_id
        regex = self._regex
        eng = self._engine
        cancel = threading.Event()
        self._cancel = cancel

        run_async(
            lambda: search_mod.run_search(self.project.path, eng, query, regex=regex, cancel=cancel),
            lambda res, err: self._on_search_done(sid, query, regex, res, err),
        )
        return False

    def _on_search_done(self, sid: int, query: str, regex: bool, res: search_mod.SearchResult | None, err):
        if self._closed or sid != self._search_id:
            return
        self._cancel = None
        if err is not None:
            self._clear_list()
            self._set_status(str(err), kind="error")
            return
        if res is None or res.cancelled:
            return
        if res.error:
            self._clear_list()
            first = next((line.strip() for line in res.error.splitlines() if line.strip()), res.error.strip())
            self._set_status(first, kind="error")
            return

        self._clear_list()
        if res.timed_out:
            self._set_status(tr("{label} : délai dépassé ({secs} s).", label=tr("Rechercher"), secs=10), kind="warning")
        elif not res.matches:
            self._set_status(tr("Aucun résultat"))
        else:
            count = tr_n("{n} résultat", "{n} résultats", len(res.matches))
            if res.truncated:
                trunc = tr("Résultats tronqués à {n}", n=len(res.matches))
                self._set_status(f"{count} · {trunc}", kind="warning")
            else:
                self._set_status(count)

        assert self.list is not None
        prev_path = None
        for m in res.matches:
            show_path = m.path != prev_path
            prev_path = m.path
            self.list.append(SearchResultRow(m, show_path, query, regex))

        first_row = self.list.get_first_child()
        if isinstance(first_row, SearchResultRow):
            self.list.select_row(first_row)

    def _move(self, step: int):
        rows = self._rows()
        if not rows or self.list is None or self.search is None:
            return
        current = self.list.get_selected_row()
        index = rows.index(current) if current in rows else -1
        target = rows[max(0, min(len(rows) - 1, index + step))]
        self.list.select_row(target)
        target.grab_focus()
        self._focus_search()

    def _on_key(self, _controller, keyval, _keycode, state) -> bool:
        if keyval == Gdk.KEY_Escape:
            self.close()
            return True
        if self._engine is None or self.search is None or self.list is None:
            return False
        ctrl = bool(state & Gdk.ModifierType.CONTROL_MASK)
        if ctrl and keyval in (Gdk.KEY_r, Gdk.KEY_R):
            if self.regex_btn is not None:
                self.regex_btn.set_active(not self._regex)
            return True
        if keyval in (Gdk.KEY_Return, Gdk.KEY_KP_Enter):
            if self._debounce_id is not None and len(self.search.get_text()) >= MIN_CHARS:
                GLib.source_remove(self._debounce_id)
                self._debounce_id = None
                self._start_search()
                return True
            alt = bool(state & Gdk.ModifierType.ALT_MASK)
            row = self.list.get_selected_row()
            if not isinstance(row, SearchResultRow):
                rows = self._rows()
                row = rows[0] if rows else None
            if isinstance(row, SearchResultRow):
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
        if isinstance(row, SearchResultRow):
            self._open(row, alt=False)

    def _open(self, row: SearchResultRow, *, alt: bool):
        match = row.match
        self.close()
        GLib.idle_add(
            lambda: (self.window.open_project_file(match.path, line=match.line, col=match.col, alt=alt), False)[1]
        )

    def _on_closed(self, *_args):
        self._closed = True
        self._cancel_inflight()
