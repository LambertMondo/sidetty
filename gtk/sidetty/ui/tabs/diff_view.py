"""Affichage d'un diff ou d'un commit, ouvert dans un onglet à côté des terminaux : en une
colonne, ou côte à côte (avant | après) quand la place le permet, avec le code coloré (Pygments)
et les parties modifiées surlignées dans les lignes. Le texte vient de `diff_model.py` ; même
affichage que `tui/src/ui/diff_view.rs`."""

from gi.repository import Gdk, GLib, Gtk, Pango

from ...git import diff as diff_model
from ...text import highlight as highlight_mod
from ...i18n import tr
from ...util import run_async, safe_text

# Couleurs des étiquettes communes aux deux tampons (une colonne, et les deux côtés).
TAGS = {
    "add": {"paragraph-background": "rgba(46,194,126,0.16)"},
    "del": {"paragraph-background": "rgba(237,51,59,0.16)"},
    "add-em": {"background": "rgba(46,194,126,0.40)"},
    "del-em": {"background": "rgba(237,51,59,0.40)"},
    "gutter": {"foreground": "#8a8a90"},
    "gutter-add": {"foreground": "#2ec27e"},
    "gutter-del": {"foreground": "#e5534b"},
    "hunk": {"foreground": "#3584e4", "paragraph-background": "rgba(53,132,228,0.10)"},
    "file": {"weight": Pango.Weight.BOLD, "paragraph-background": "rgba(127,127,127,0.14)", "pixels-above-lines": 10},
    "meta": {"foreground": "#8a8a90"},
    "commit": {"weight": Pango.Weight.BOLD, "foreground": "#e5a50a"},
}


class _WidthWatch(Gtk.BoxLayout):
    """Disposition verticale qui signale la largeur reçue (en GTK 4, un `Gtk.Box` confie son
    placement à sa disposition : c'est là qu'on apprend sa largeur)."""

    def __init__(self, on_width):
        super().__init__(orientation=Gtk.Orientation.VERTICAL)
        self.on_width = on_width

    def do_allocate(self, widget, width, height, baseline):
        Gtk.BoxLayout.do_allocate(self, widget, width, height, baseline)
        self.on_width(width)


class DiffView(Gtk.Box):
    __gtype_name__ = "SidettyDiffView"

    def __init__(self, loader, subtitle, on_edit=None, window=None):
        super().__init__(orientation=Gtk.Orientation.VERTICAL)
        self.set_layout_manager(_WidthWatch(self._on_width))
        self.loader = loader
        self.on_edit = on_edit
        self.window = window
        self._token = None
        self._starts = {"unified": [], "split": []}
        self._width = 0
        self._mode_pending = False
        self._highlight_tags = []

        bar = Gtk.Box(spacing=6)
        bar.add_css_class("diff-toolbar")
        self.subtitle = Gtk.Label(label=subtitle, xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.MIDDLE)
        self.subtitle.add_css_class("dim-label")
        self.subtitle.add_css_class("caption")
        self.narrow = Gtk.Label(label=tr("trop étroit pour deux colonnes"), visible=False)
        self.narrow.add_css_class("dim-label")
        self.narrow.add_css_class("caption")
        self.spinner = Gtk.Spinner()
        # Boutons visibles, avec leur touche, pour ne pas avoir à la deviner.
        self.prev_btn = self._bar_button(tr("◂ précédent (p)"), lambda *_: self.jump(False))
        self.next_btn = self._bar_button(tr("suivant (n) ▸"), lambda *_: self.jump(True))
        self.split_btn = self._bar_button("", lambda *_: self.toggle_split())
        refresh = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Actualiser"))
        refresh.add_css_class("flat")
        refresh.connect("clicked", lambda *_: self.reload())
        for widget in (self.subtitle, self.narrow, self.spinner, self.prev_btn, self.next_btn, self.split_btn, refresh):
            bar.append(widget)

        # Une colonne.
        self.buffer = self._new_buffer()
        self.view = self._new_view(self.buffer)
        unified = Gtk.ScrolledWindow(hexpand=True, vexpand=True)
        unified.set_child(self.view)
        # Côte à côte : deux vues qui défilent ensemble verticalement.
        self.left_buffer, self.right_buffer = self._new_buffer(), self._new_buffer()
        self.left_view, self.right_view = self._new_view(self.left_buffer), self._new_view(self.right_buffer)
        left = Gtk.ScrolledWindow(hexpand=True, vexpand=True)
        left.set_child(self.left_view)
        right = Gtk.ScrolledWindow(hexpand=True, vexpand=True)
        right.set_child(self.right_view)
        right.set_vadjustment(left.get_vadjustment())
        self._left_scroller = left
        sides = Gtk.Box(homogeneous=True)
        sides.append(left)
        sides.append(right)
        right.add_css_class("diff-right")

        self.stack = Gtk.Stack(hexpand=True, vexpand=True)
        self.stack.add_named(unified, "unified")
        self.stack.add_named(sides, "split")
        self.append(bar)
        self.append(self.stack)
        # Le réglage peut avoir changé dans un autre onglet de diff : relu à chaque affichage.
        self.connect("map", lambda *_: self._queue_mode())
        self._apply_mode()
        self.reload()

    # -- construction --------------------------------------------------------- #

    @staticmethod
    def _bar_button(label, callback):
        button = Gtk.Button(label=label)
        button.add_css_class("flat")
        button.connect("clicked", callback)
        return button

    def _new_buffer(self):
        buffer = Gtk.TextBuffer()
        table = buffer.get_tag_table()
        for name, props in TAGS.items():
            tag = Gtk.TextTag(name=name)
            for key, value in props.items():
                tag.set_property(key, value)
            table.add(tag)
        return buffer

    def _new_view(self, buffer):
        view = Gtk.TextView(
            buffer=buffer,
            editable=False,
            cursor_visible=False,
            monospace=True,
            wrap_mode=Gtk.WrapMode.NONE,
            top_margin=6,
            bottom_margin=24,
            left_margin=4,
            right_margin=12,
        )
        view.add_css_class("diff-view")
        keys = Gtk.EventControllerKey()
        keys.connect("key-pressed", self._on_key_pressed)
        view.add_controller(keys)
        return view

    def _colors(self):
        return self.window.terminal_colors() if self.window is not None else None

    def _setting(self, key, default):
        return bool(self.window.settings.get(key, default)) if self.window is not None else default

    def _tag_color(self, name):
        """Couleur d'une étiquette de coloration (`hl-N` : palette du thème ; `hl-dim` : texte atténué)."""
        colors = self._colors()
        if colors is None:
            return None
        if name != "hl-dim":
            return colors["palette"][int(name[3:])]
        fg, bg = Gdk.RGBA(), Gdk.RGBA()
        if not (fg.parse(colors["foreground"]) and bg.parse(colors["background"])):
            return colors["foreground"]
        mix = [round(255 * (0.6 * a + 0.4 * b)) for a, b in ((fg.red, bg.red), (fg.green, bg.green), (fg.blue, bg.blue))]
        return "#{:02x}{:02x}{:02x}".format(*mix)

    def apply_theme(self, _dark=None):
        """Suit le thème choisi : couleurs de la coloration syntaxique."""
        for tag in self._highlight_tags:
            color = self._tag_color(tag.get_property("name"))
            if color is not None:
                tag.set_property("foreground", color)

    # -- une colonne ou côte à côte ------------------------------------------- #

    def focus_view(self):
        self._active_view().grab_focus()

    def _active_view(self):
        return self.left_view if self.stack.get_visible_child_name() == "split" else self.view

    def _split_width(self):
        """Largeur (en pixels) en dessous de laquelle le diff reste en une colonne."""
        layout = self.view.create_pango_layout("0" * 10)
        char_w = max(1, layout.get_pixel_size()[0] / 10)
        return diff_model.MIN_SPLIT_COLUMNS * char_w + 40

    def _on_width(self, width):
        if width != self._width:
            self._width = width
            self._queue_mode()

    def _queue_mode(self):
        if not self._mode_pending:
            self._mode_pending = True
            GLib.idle_add(self._apply_mode)

    def _apply_mode(self):
        self._mode_pending = False
        want = self.window.diff_split if self.window is not None else True
        fits = self._width == 0 or self._width >= self._split_width()
        mode = "split" if want and fits else "unified"
        if self.stack.get_visible_child_name() != mode:
            focused = self._active_view().has_focus()
            self.stack.set_visible_child_name(mode)
            if focused:
                self._active_view().grab_focus()
        self.narrow.set_visible(want and not fits)
        self.split_btn.set_label(tr("▤ une colonne (v)") if want else tr("◫ côte à côte (v)"))
        return False

    def toggle_split(self):
        """Côte à côte ou une colonne (réglage de la fenêtre, suivi par les autres diffs)."""
        if self.window is not None:
            self.window.diff_split = not self.window.diff_split
        self._apply_mode()

    # -- navigation ----------------------------------------------------------- #

    def jump(self, forward):
        """Fait défiler jusqu'au bloc modifié suivant (ou précédent)."""
        view = self._active_view()
        mode = self.stack.get_visible_child_name()
        rect = view.get_visible_rect()
        res = view.get_line_at_y(rect.y)
        top = (res[0] if isinstance(res, tuple) else res).get_line()
        target = diff_model.jump_target(self._starts[mode], top, forward)
        adj = view.get_vadjustment()
        at_end = adj is not None and adj.get_value() >= adj.get_upper() - adj.get_page_size() - 1
        if target is None or (forward and at_end):
            if self.window is not None:
                self.window.toast(tr("Pas d'autre bloc modifié plus bas") if forward else tr("Pas d'autre bloc modifié plus haut"))
            return
        buffer = view.get_buffer()
        ok, it = buffer.get_iter_at_line(target)
        if not ok:
            return
        mark = buffer.get_mark("sidetty-jump") or buffer.create_mark("sidetty-jump", it, True)
        buffer.move_mark(mark, it)
        view.scroll_to_mark(mark, 0.0, True, 0.0, 0.0)

    def _on_key_pressed(self, _controller, keyval, _keycode, state):
        mods = state & (Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SUPER_MASK)
        if mods:
            return False
        if keyval == Gdk.KEY_e and self.on_edit is not None:
            self.on_edit()
            return True
        if keyval in (Gdk.KEY_n, Gdk.KEY_braceright):
            self.jump(True)
            return True
        if keyval in (Gdk.KEY_p, Gdk.KEY_braceleft):
            self.jump(False)
            return True
        if keyval == Gdk.KEY_v:
            self.toggle_split()
            return True
        return False

    # -- chargement ----------------------------------------------------------- #

    def reload(self):
        token = object()
        self._token = token
        self.spinner.start()
        highlight_on = self._setting("syntax_highlight", True)

        def work():
            model = diff_model.parse(safe_text(self.loader()))
            syntax = diff_model.syntax_spans(model, highlight_mod.spans) if highlight_on else None
            unified = diff_model.render_unified(model, syntax)
            split = diff_model.render_split(model, diff_model.split_rows(model.rows), syntax)
            return unified, split

        def done(result, error):
            if self._token is not token:
                return
            self.spinner.stop()
            if error is not None:
                message = tr("Impossible d'afficher le diff :\n\n{err}", err=error)
                for buffer in (self.buffer, self.left_buffer, self.right_buffer):
                    buffer.set_text(message if buffer is not self.right_buffer else "")
                self._starts = {"unified": [], "split": []}
                self.prev_btn.set_visible(False)
                self.next_btn.set_visible(False)
                return
            (text, ranges, starts), (left, left_ranges, right, right_ranges, split_starts) = result
            self._fill(self.buffer, text, ranges)
            self._fill(self.left_buffer, left, left_ranges)
            self._fill(self.right_buffer, right, right_ranges)
            self._starts = {"unified": starts, "split": split_starts}
            has_blocks = bool(starts)
            self.prev_btn.set_visible(has_blocks)
            self.next_btn.set_visible(has_blocks)

        run_async(work, done)

    def _fill(self, buffer, text, ranges):
        buffer.set_text(text)
        table = buffer.get_tag_table()
        for start, end, name in ranges:
            if table.lookup(name) is None:
                tag = Gtk.TextTag(name=name)
                color = self._tag_color(name) if name.startswith("hl-") else None
                if color is not None:
                    tag.set_property("foreground", color)
                table.add(tag)
                if name.startswith("hl-"):
                    self._highlight_tags.append(tag)
            buffer.apply_tag_by_name(name, buffer.get_iter_at_offset(start), buffer.get_iter_at_offset(end))
