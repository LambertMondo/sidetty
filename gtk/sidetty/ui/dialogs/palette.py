"""Palette de commandes : toutes les actions, avec recherche (Ctrl+Espace)."""

import unicodedata

from gi.repository import Adw, Gdk, GLib, Gtk, Pango

from ...i18n import tr
from ...util import safe_text


def fold(text):
    """Sans accents, en minuscules : « thème » se trouve en tapant « theme »."""
    normalized = unicodedata.normalize("NFD", text)
    return "".join(c for c in normalized if not unicodedata.combining(c)).lower()


class PaletteRow(Gtk.ListBoxRow):
    __gtype_name__ = "SidettyPaletteRow"

    def __init__(self, label, keys, callback):
        super().__init__()
        label_safe = safe_text(label)
        keys_safe = safe_text(keys)
        self.search_text = fold(label_safe)
        self.callback = callback
        box = Gtk.Box(spacing=12, margin_start=10, margin_end=10, margin_top=5, margin_bottom=5)
        title = Gtk.Label(label=label_safe, xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        shortcut = Gtk.Label(label=keys_safe)
        shortcut.add_css_class("dim-label")
        shortcut.add_css_class("caption")
        box.append(title)
        box.append(shortcut)
        self.set_child(box)
        if callback is None:
            self.set_sensitive(False)
            self.set_activatable(False)


class CommandPalette(Adw.Dialog):
    __gtype_name__ = "SidettyCommandPalette"

    def __init__(self, entries, title=None, placeholder=None, empty_label=None):
        if title is None:
            title = tr("Commandes")
        if placeholder is None:
            placeholder = tr("Tape pour filtrer : diviser, commit, thème, projet…")
        super().__init__(title=title, content_width=600, content_height=540)
        self.search = Gtk.SearchEntry(placeholder_text=placeholder, hexpand=True)
        self.search.connect("search-changed", self._on_search_changed)
        self.search.connect("activate", self._on_activate)
        keys = Gtk.EventControllerKey()
        keys.connect("key-pressed", self._on_key)
        self.search.add_controller(keys)

        self.list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.BROWSE)
        self.list.add_css_class("navigation-sidebar")
        self.list.set_filter_func(self._filter)
        self.list.connect("row-activated", lambda _l, row: self._run(row))
        if empty_label:
            empty = Gtk.Label(label=empty_label, margin_top=16, margin_bottom=16)
            empty.add_css_class("dim-label")
            self.list.set_placeholder(empty)
        for label, keys_text, callback in entries:
            self.list.append(PaletteRow(label, keys_text, callback))

        scroller = Gtk.ScrolledWindow(vexpand=True, hscrollbar_policy=Gtk.PolicyType.NEVER)
        scroller.set_child(self.list)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8, margin_top=8, margin_bottom=8, margin_start=10, margin_end=10)
        box.append(self.search)
        box.append(scroller)
        toolbar = Adw.ToolbarView()
        toolbar.add_top_bar(Adw.HeaderBar())
        toolbar.set_content(box)
        self.set_child(toolbar)
        self.set_focus(self.search)
        self._select_first()

    def _visible_rows(self):
        rows = []
        row = self.list.get_first_child()
        while row is not None:
            if isinstance(row, PaletteRow) and row.get_child_visible() and row.get_sensitive():
                rows.append(row)
            row = row.get_next_sibling()
        return rows

    def _filter(self, row):
        words = fold(self.search.get_text()).split()
        return all(word in row.search_text for word in words)

    def _select_first(self):
        rows = self._visible_rows()
        if rows:
            self.list.select_row(rows[0])

    def _on_search_changed(self, *_args):
        self.list.invalidate_filter()
        GLib.idle_add(lambda: (self.get_mapped() and self._select_first(), False)[1])

    def _move(self, step):
        rows = self._visible_rows()
        if not rows:
            return
        current = self.list.get_selected_row()
        index = rows.index(current) if current in rows else -1
        target = rows[max(0, min(len(rows) - 1, index + step))]
        self.list.select_row(target)
        target.grab_focus()
        # Gtk.SearchEntry n'a pas grab_focus_without_selecting en GTK 4 : on passe par son
        # champ de texte interne, pour garder le focus (et la saisie) sans tout sélectionner.
        text = self.search.get_delegate()
        if text is not None:
            text.grab_focus_without_selecting()
        else:
            self.search.grab_focus()

    def _on_key(self, _controller, keyval, _keycode, _state):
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

    def _on_activate(self, *_args):
        row = self.list.get_selected_row()
        if row is None:
            rows = self._visible_rows()
            row = rows[0] if rows else None
        if row is not None:
            self._run(row)

    def _run(self, row):
        callback = row.callback
        if callback is None:
            return
        self.close()
        GLib.idle_add(lambda: (callback(), False)[1])
