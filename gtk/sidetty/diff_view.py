"""Affichage d'un diff ou d'un commit, ouvert dans un onglet à côté des terminaux."""

import re

from gi.repository import Gdk, Gtk, Pango

from .i18n import tr
from .util import run_async, safe_text

HUNK_RE = re.compile(r"^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@")
MAX_LINES = 40_000
META_PREFIXES = (
    "index ", "--- ", "+++ ", "new file mode", "deleted file mode", "similarity index",
    "dissimilarity index", "rename from", "rename to", "copy from", "copy to", "old mode",
    "new mode", "Binary files",
)


def render_diff(text):
    """Transforme un diff en (texte_affiché, [(début, fin, tag)]) avec numéros de ligne."""
    out = []
    ranges = []
    pos = 0
    old = new = 0
    in_hunk = False
    blank = " " * 5

    def emit(line, tag=None, gutter=None, gutter_tag="gutter"):
        # Le tag couvre toute la ligne, gouttière comprise : GTK lit le fond de
        # paragraphe (paragraph-background) sur le tout premier caractère.
        nonlocal pos
        start = pos
        if gutter is not None:
            out.append(gutter)
            ranges.append((pos, pos + len(gutter), gutter_tag))
            pos += len(gutter)
        out.append(line + "\n")
        pos += len(line) + 1
        if tag:
            ranges.append((start, pos, tag))

    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    truncated = len(lines) > MAX_LINES
    for line in lines[:MAX_LINES]:
        if line.startswith(("diff --git", "diff --cc", "diff --combined")):
            in_hunk = False
            emit(line, "file")
        elif not in_hunk and line.startswith(META_PREFIXES):
            emit(line, "meta")
        elif line.startswith("@@"):
            match = HUNK_RE.match(line)
            if match:
                old, new = int(match.group(1)), int(match.group(2))
            in_hunk = True
            emit(line, "hunk")
        elif in_hunk and line.startswith("+"):
            emit(line, "add", f"{blank} {new:>5} ", "gutter-add")
            new += 1
        elif in_hunk and line.startswith("-"):
            emit(line, "del", f"{old:>5} {blank} ", "gutter-del")
            old += 1
        elif in_hunk and line.startswith(" "):
            emit(line, None, f"{old:>5} {new:>5} ")
            old += 1
            new += 1
        elif in_hunk and line.startswith("\\"):
            emit(line, "meta")
        else:
            in_hunk = False
            tag = "commit" if line.startswith("commit ") else None
            emit(line, tag)
    if truncated:
        emit(tr("… {n} lignes supplémentaires non affichées", n=len(lines) - MAX_LINES), "meta")
    return "".join(out), ranges


class DiffView(Gtk.Box):
    __gtype_name__ = "SidettyDiffView"

    def __init__(self, loader, subtitle, on_edit=None):
        super().__init__(orientation=Gtk.Orientation.VERTICAL)
        self.loader = loader
        self.on_edit = on_edit
        self._token = None

        bar = Gtk.Box(spacing=6)
        bar.add_css_class("diff-toolbar")
        self.subtitle = Gtk.Label(label=subtitle, xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.MIDDLE)
        self.subtitle.add_css_class("dim-label")
        self.subtitle.add_css_class("caption")
        self.spinner = Gtk.Spinner()
        refresh = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Actualiser"))
        refresh.add_css_class("flat")
        refresh.connect("clicked", lambda *_: self.reload())
        bar.append(self.subtitle)
        bar.append(self.spinner)
        bar.append(refresh)

        self.buffer = Gtk.TextBuffer()
        table = self.buffer.get_tag_table()
        for name, props in {
            "add": {"paragraph-background": "rgba(46,194,126,0.16)"},
            "del": {"paragraph-background": "rgba(237,51,59,0.16)"},
            "gutter": {"foreground": "#8a8a90"},
            "gutter-add": {"foreground": "#2ec27e"},
            "gutter-del": {"foreground": "#e5534b"},
            "hunk": {"foreground": "#3584e4", "paragraph-background": "rgba(53,132,228,0.10)"},
            "file": {"weight": Pango.Weight.BOLD, "paragraph-background": "rgba(127,127,127,0.14)", "pixels-above-lines": 10},
            "meta": {"foreground": "#8a8a90"},
            "commit": {"weight": Pango.Weight.BOLD, "foreground": "#e5a50a"},
        }.items():
            tag = Gtk.TextTag(name=name)
            for key, value in props.items():
                tag.set_property(key, value)
            table.add(tag)

        self.view = Gtk.TextView(
            buffer=self.buffer,
            editable=False,
            cursor_visible=False,
            monospace=True,
            wrap_mode=Gtk.WrapMode.NONE,
            top_margin=6,
            bottom_margin=24,
            left_margin=4,
            right_margin=12,
        )
        self.view.add_css_class("diff-view")
        keys = Gtk.EventControllerKey()
        keys.connect("key-pressed", self._on_key_pressed)
        self.view.add_controller(keys)
        scroller = Gtk.ScrolledWindow(hexpand=True, vexpand=True)
        scroller.set_child(self.view)
        self.append(bar)
        self.append(scroller)
        self.reload()

    def focus_view(self):
        self.view.grab_focus()

    def _on_key_pressed(self, _controller, keyval, _keycode, state):
        mods = state & (Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SUPER_MASK)
        if mods:
            return False
        if keyval == Gdk.KEY_e and self.on_edit is not None:
            self.on_edit()
            return True
        return False

    def reload(self):
        token = object()
        self._token = token
        self.spinner.start()

        def work():
            return render_diff(safe_text(self.loader()))

        def done(result, error):
            if self._token is not token:
                return
            self.spinner.stop()
            if error is not None:
                self.buffer.set_text(tr("Impossible d'afficher le diff :\n\n{err}", err=error))
                return
            text, ranges = result
            self.buffer.set_text(text)
            for start, end, tag in ranges:
                self.buffer.apply_tag_by_name(
                    tag, self.buffer.get_iter_at_offset(start), self.buffer.get_iter_at_offset(end)
                )

        run_async(work, done)
