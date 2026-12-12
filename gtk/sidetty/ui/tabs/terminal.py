"""Terminaux VTE (le moteur du terminal GNOME) et onglets divisibles en panneaux."""

import math
import os
import shlex
import signal
import time

from gi.repository import Gdk, Gio, GLib, GObject, Gtk, Pango, PangoCairo, Vte

from ...config import session as session_mod
from ...terminal.command_watch import CommandWatch
from ...i18n import tr, tr_n
from ...text.links import COMMIT_REGEX, PATH_REGEX, URL_REGEX, Link, extract_visible_links, find_links
from ..logo import LogoArea
from ...terminal.history import (
    PCRE2_CASELESS,
    PCRE2_MULTILINE,
    PCRE2_UCP,
    PCRE2_UTF,
    page_scroll_target,
    resolve_foreground_process,
    scroll_offset_lines,
    search_flags,
    shell_comm_names,
)

BUSY_WINDOW = 1.5  # secondes : un programme qui vient d'écrire est « au travail »

def _rgba(spec):
    color = Gdk.RGBA()
    color.parse(spec)
    return color


class Terminal(Vte.Terminal):
    __gtype_name__ = "SidettyTerminal"
    __gsignals__ = {
        "activity": (GObject.SignalFlags.RUN_FIRST, None, ()),
        "attention": (GObject.SignalFlags.RUN_FIRST, None, ()),
        "title-updated": (GObject.SignalFlags.RUN_FIRST, None, ()),
        "exited": (GObject.SignalFlags.RUN_FIRST, None, ()),
    }

    def __init__(self, cwd, settings, colors, zoom=1.0, project_path=None, initial_input=None):
        super().__init__()
        self.start_cwd = cwd
        self.project_path = project_path or cwd
        self.settings = settings
        self.initial_input = initial_input
        self.child_pid = -1
        self._shell_comms = frozenset()
        self.has_exited = False
        self._terminated = False
        self.title = ""
        self.program_title = None  # titre posé par le programme en cours (ex. Claude Code)
        self.last_output = 0.0
        self.cmd_watch = CommandWatch()
        self._popover = None
        self._menu_link = None

        self.set_hexpand(True)
        self.set_vexpand(True)
        self.set_scrollback_lines(int(settings.get("scrollback") or 10000))
        self.set_mouse_autohide(True)
        self.set_allow_hyperlink(True)
        self.set_audible_bell(False)
        self.set_scroll_on_keystroke(True)
        self.set_scroll_on_output(False)
        self.set_cursor_blink_mode(Vte.CursorBlinkMode.SYSTEM)
        self.set_font(Pango.FontDescription.from_string(settings["font"]))
        self.set_font_scale(zoom)
        self.apply_theme(colors)

        self._url_tag = None
        self._path_tag = None
        self._commit_tag = None
        base_flags = PCRE2_UTF | PCRE2_UCP | PCRE2_MULTILINE
        for attr, pattern, flags in (
            ("_url_tag", URL_REGEX, base_flags | PCRE2_CASELESS),
            ("_path_tag", PATH_REGEX, base_flags),
            ("_commit_tag", COMMIT_REGEX, base_flags),
        ):
            try:
                regex = Vte.Regex.new_for_match(pattern, -1, flags)
                tag = self.match_add_regex(regex, 0)
                self.match_set_cursor_name(tag, "pointer")
                setattr(self, attr, tag)
            except GLib.Error:
                pass

        self.connect("child-exited", self._on_child_exited)
        self.connect("bell", lambda *_: self.emit("attention"))
        self.connect("contents-changed", self._on_contents_changed)
        try:
            self.connect("termprop-changed", self._on_termprop_changed)  # VTE ≥ 0.78
        except TypeError:
            self.connect("window-title-changed", self._on_window_title_changed)  # VTE plus ancien

        keys = Gtk.EventControllerKey()
        keys.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        keys.connect("key-pressed", self._on_key_pressed)
        self.add_controller(keys)

        click = Gtk.GestureClick(button=0)
        click.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        click.connect("pressed", self._on_pressed)
        self.add_controller(click)

        drop = Gtk.DropTarget.new(Gdk.FileList, Gdk.DragAction.COPY)
        drop.connect("drop", self._on_drop)
        self.add_controller(drop)

        actions = Gio.SimpleActionGroup()
        for name, callback in (
            ("copy", lambda *_: self.copy_clipboard_format(Vte.Format.TEXT)),
            ("paste", lambda *_: self.paste_clipboard()),
            ("select-all", lambda *_: self.select_all()),
            ("open-link", lambda *_: self._open_link(self._menu_link)),
            ("open-in-editor", lambda *_: self._open_link(self._menu_link, in_editor=True)),
            ("copy-link", self._copy_link),
        ):
            action = Gio.SimpleAction.new(name, None)
            action.connect("activate", callback)
            actions.add_action(action)
        self.insert_action_group("term", actions)

    # -- processus ----------------------------------------------------------- #

    def spawn(self):
        shell = self.settings.get("shell") or Vte.get_user_shell() or os.environ.get("SHELL") or "/bin/sh"
        self._shell_comms = shell_comm_names(shell)
        cwd = self.start_cwd if os.path.isdir(self.start_cwd) else os.path.expanduser("~")
        env = ["TERM_PROGRAM=sidetty", "COLORTERM=truecolor"]
        from ...launch import nested

        if nested.HOST_SOCKET:
            env.append(f"{nested.ENV_VAR}={nested.HOST_SOCKET}")
        if self.settings.get("agents", True):
            from ... import __version__, agents

            env += [
                f"SIDETTY={__version__}",
                f"SIDETTY_PROJECT={self.project_path}",
                f"SIDETTY_AGENTS_DIR={agents.agents_dir()}",
                f"SIDETTY_AGENT_CMD={agents.agent_cmd()}",
            ]
        self.spawn_async(
            pty_flags=Vte.PtyFlags.DEFAULT,
            working_directory=cwd,
            argv=[shell],
            envv=env,
            spawn_flags=GLib.SpawnFlags.DEFAULT,
            child_setup=None,
            timeout=-1,
            cancellable=None,
            callback=self._on_spawned,
        )

    def _on_spawned(self, _terminal, pid, error, *_args):
        if error is not None:
            msg = tr("sidetty : impossible de lancer le shell ({err})", err=error.message)
            self.feed(f"\r\n{msg}\r\n".encode())
            return
        self.child_pid = pid
        if self._terminated:
            try:
                os.kill(pid, signal.SIGHUP)
            except (ProcessLookupError, PermissionError):
                pass
            return
        if self.initial_input:
            self.feed_child(self.initial_input.encode("utf-8"))
            self.initial_input = None

    def _on_child_exited(self, _terminal, _status):
        self.has_exited = True
        self.emit("exited")

    def terminate(self):
        self._terminated = True
        if self.child_pid > 0 and not self.has_exited:
            try:
                os.kill(self.child_pid, signal.SIGHUP)
            except (ProcessLookupError, PermissionError):
                pass

    def foreground_process(self):
        """Nom du programme au premier plan (ex. « claude »), ou None si le shell est au repos."""
        pty = self.get_pty()
        if pty is None or self.child_pid <= 0 or self.has_exited:
            return None
        try:
            pgrp = os.tcgetpgrp(pty.get_fd())
        except OSError:
            return None
        if pgrp <= 0:
            return None
        try:
            with open(f"/proc/{pgrp}/comm", encoding="utf-8") as handle:
                comm = handle.read()
        except OSError:
            comm = None
        return resolve_foreground_process(pgrp, self.child_pid, comm, self._shell_comms)

    def foreground_argv(self):
        """Arguments du programme au premier plan (`/proc/<pgrp>/cmdline`), ou None."""
        pty = self.get_pty()
        if pty is None or self.child_pid <= 0 or self.has_exited:
            return None
        try:
            pgrp = os.tcgetpgrp(pty.get_fd())
            if pgrp <= 0:
                return None
            with open(f"/proc/{pgrp}/cmdline", "rb") as handle:
                raw = handle.read()
        except OSError:
            return None
        return [os.fsdecode(arg) for arg in raw.split(b"\0")[:-1]] or None

    def screen_top_text(self):
        """Texte de la première ligne de l'écran (barre de titre d'un éditeur plein écran)."""
        get_text = getattr(self, "get_text_format", None)
        if get_text is None:
            return ""
        res = get_text(Vte.Format.TEXT)
        text = res[0] if isinstance(res, tuple) else res
        return (text or "").split("\n", 1)[0]

    def current_dir(self):
        try:
            uri = self.ref_termprop_uri(Vte.TERMPROP_CURRENT_DIRECTORY_URI)
            if uri is not None and uri.get_path():
                return uri.get_path()
        except (GLib.Error, TypeError, AttributeError):
            pass
        if self.child_pid > 0 and not self.has_exited:
            try:
                return os.readlink(f"/proc/{self.child_pid}/cwd")
            except OSError:
                pass
        return self.start_cwd

    # -- apparence ------------------------------------------------------------ #

    def apply_theme(self, colors):
        """colors : un thème de themes/themes.toml (foreground, background, palette)."""
        self.set_colors(_rgba(colors["foreground"]), _rgba(colors["background"]), [_rgba(c) for c in colors["palette"]])

    def _on_contents_changed(self, *_args):
        self.last_output = time.monotonic()
        self.emit("activity")

    def _set_title(self, value):
        self.title = value or ""
        # Le titre posé par l'invite du shell (« utilisateur@machine: chemin ») est ignoré.
        self.program_title = self.title if self.foreground_process() else None
        self.emit("title-updated")

    def _on_window_title_changed(self, *_args):
        self._set_title(self.get_window_title())

    def _on_termprop_changed(self, _terminal, name):
        if name == Vte.TERMPROP_XTERM_TITLE:
            value = self.get_termprop_string(name)
            if isinstance(value, tuple):
                value = value[0]
            self._set_title(value)

    def state(self):
        """« idle » (shell au repos), « running » (programme lancé) ou « busy » (il écrit)."""
        if self.foreground_process() is None:
            return "idle"
        return "busy" if time.monotonic() - self.last_output < BUSY_WINDOW else "running"

    def label(self):
        """Nom d'onglet : le dossier au repos, sinon le titre du programme ou son nom."""
        name = self.foreground_process()
        if name is None:
            directory = self.current_dir()
            if directory == os.path.expanduser("~"):
                return "~"
            return os.path.basename(directory.rstrip("/")) or "/"
        return (self.program_title or "").strip() or name

    # -- clavier, souris, glisser-déposer -------------------------------------- #

    def _on_key_pressed(self, _controller, keyval, _keycode, state):
        mods = state & Gtk.accelerator_get_default_mod_mask()
        if mods == (Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.SHIFT_MASK):
            if keyval in (Gdk.KEY_C, Gdk.KEY_c):
                self.copy_clipboard_format(Vte.Format.TEXT)
                return True
            if keyval in (Gdk.KEY_V, Gdk.KEY_v):
                self.paste_clipboard()
                return True
            if keyval in (Gdk.KEY_A, Gdk.KEY_a):
                self.select_all()
                return True
        if mods == Gdk.ModifierType.SHIFT_MASK and keyval in (Gdk.KEY_Return, Gdk.KEY_KP_Enter):
            if self.foreground_process() is not None:
                self.feed_child(b"\x1b\r")
                return True
        return False

    def _link_at(self, x, y):
        link = self.check_hyperlink_at(x, y)
        if link:
            return Link("url", 0, len(link), link)
        match = self.check_match_at(x, y)
        tag = None
        if isinstance(match, tuple):
            tag = match[1] if len(match) > 1 else None
            match = match[0]
        if not match:
            return None
        if tag is not None and tag == self._url_tag:
            return Link("url", 0, len(match), match)
        found = find_links(match)
        return found[0] if found else None

    def visible_links(self):
        """Renvoie `[(Link, [(ligne_vis, col, largeur), ...])]` sur la zone visible."""
        row_count = int(self.get_row_count())
        col_count = int(self.get_column_count())
        if row_count <= 0 or col_count <= 0:
            return []
        adj = self.get_vadjustment()
        first_row = int(adj.get_value()) if adj is not None else 0
        rows = []
        for vis_row in range(row_count):
            row = first_row + vis_row
            res = self.get_text_range_format(Vte.Format.TEXT, row, 0, row, col_count - 1)
            text = res[0] if isinstance(res, tuple) else res
            rows.append((vis_row, text or ""))
        return extract_visible_links(rows, col_count)

    def _on_pressed(self, gesture, _n_press, x, y):
        button = gesture.get_current_button()
        state = gesture.get_current_event_state()
        if button == 1 and state & Gdk.ModifierType.CONTROL_MASK:
            link = self._link_at(x, y)
            if link:
                gesture.set_state(Gtk.EventSequenceState.CLAIMED)
                self._open_link(link)
                return
        if button == 3:
            gesture.set_state(Gtk.EventSequenceState.CLAIMED)
            self.grab_focus()
            self._show_menu(x, y)
            return
        gesture.set_state(Gtk.EventSequenceState.DENIED)

    def _open_link(self, link, in_editor=None):
        if link is None:
            return
        root = self.get_root()
        if root is not None and hasattr(root, "open_link"):
            root.open_link(link, cwd=self.current_dir(), in_editor=in_editor)
        elif link.kind == "url":
            self._open_uri(link.text)

    def _open_uri(self, uri):
        if not uri:
            return
        if "://" not in uri:
            uri = "https://" + uri
        Gtk.UriLauncher.new(uri).launch(self.get_root(), None, None, None)

    def _copy_link(self, *_args):
        if not self._menu_link:
            return
        self.get_clipboard().set(self._menu_link.copy_text())
        root = self.get_root()
        if root is not None and hasattr(root, "toast"):
            root.toast(tr("Lien copié"))

    def _show_menu(self, x, y):
        self._menu_link = self._link_at(x, y)
        menu = Gio.Menu()
        edit = Gio.Menu()
        edit.append(tr("Copier"), "term.copy")
        edit.append(tr("Coller"), "term.paste")
        edit.append(tr("Tout sélectionner"), "term.select-all")
        menu.append_section(None, edit)
        if self._menu_link:
            link = Gio.Menu()
            link.append(tr("Ouvrir le lien"), "term.open-link")
            if self._menu_link.kind == "path":
                link.append(tr("Ouvrir dans l'éditeur"), "term.open-in-editor")
            link.append(tr("Copier le lien"), "term.copy-link")
            menu.append_section(None, link)
        layout = Gio.Menu()
        layout.append(tr("Diviser à droite"), "win.split-right")
        layout.append(tr("Diviser en bas"), "win.split-down")
        layout.append(tr("Nouvel onglet"), "win.new-tab")
        menu.append_section(None, layout)
        close = Gio.Menu()
        close.append(tr("Fermer ce terminal"), "win.close-pane")
        menu.append_section(None, close)

        if self._popover is not None:
            self._popover.unparent()
        popover = Gtk.PopoverMenu.new_from_model(menu)
        popover.set_has_arrow(False)
        popover.set_parent(self)
        rect = Gdk.Rectangle()
        rect.x, rect.y, rect.width, rect.height = int(x), int(y), 1, 1
        popover.set_pointing_to(rect)
        popover.connect("closed", self._on_menu_closed)
        self._popover = popover
        popover.popup()

    def _on_menu_closed(self, popover):
        def drop():
            if self._popover is popover:
                popover.unparent()
                self._popover = None
            return False

        GLib.idle_add(drop)

    def do_size_allocate(self, width, height, baseline):
        Vte.Terminal.do_size_allocate(self, width, height, baseline)
        if self._popover is not None:
            self._popover.present()

    def _on_drop(self, _target, value, _x, _y):
        paths = [f.get_path() for f in value.get_files() if f.get_path()]
        if not paths:
            return False
        self.paste_text(" ".join(shlex.quote(p) for p in paths) + " ")
        self.grab_focus()
        return True


class HintsOverlay(Gtk.DrawingArea):
    """Surimpression des étiquettes clavier (Alt+Maj+U) sur un panneau terminal."""

    __gtype_name__ = "SidettyHintsOverlay"

    def __init__(self, terminal):
        super().__init__(hexpand=True, vexpand=True, visible=False)
        self.terminal = terminal
        self.set_can_target(False)
        self._items = []  # [(label, link, [(vis_row, col, width), ...])]
        self._typed = ""
        self._fg = (0.91, 0.90, 0.89)
        self.set_draw_func(self._draw)

    def show_hints(self, items, fg_spec=None):
        self._items = items
        self._typed = ""
        if fg_spec:
            rgba = _rgba(fg_spec)
            self._fg = (rgba.red, rgba.green, rgba.blue)
        self.set_visible(True)
        self.queue_draw()

    def update_typed(self, typed):
        self._typed = typed
        self.queue_draw()

    def clear(self):
        self._items = []
        self._typed = ""
        self.set_visible(False)

    def _draw(self, _area, cr, _width, _height):
        if not self._items:
            return
        term = self.terminal
        cw = float(term.get_char_width())
        ch = float(term.get_char_height())
        if cw <= 0 or ch <= 0:
            return
        ok, rect = term.compute_bounds(self)
        ox = rect.get_x() if ok else 0.0
        oy = rect.get_y() if ok else 0.0

        font = term.get_font()
        font_desc = font.copy() if font is not None else Pango.FontDescription.from_string("monospace 11")
        scale = float(term.get_font_scale() or 1.0)
        size = font_desc.get_size()
        if size > 0 and scale != 1.0:
            font_desc.set_size(int(round(size * scale)))
        font_desc.set_weight(Pango.Weight.BOLD)

        prefix = self._typed.lower()
        fg_r, fg_g, fg_b = self._fg
        for label, _link, segments in self._items:
            if not label.startswith(prefix) or not segments:
                continue
            # Soulignement du lien.
            cr.set_source_rgba(fg_r, fg_g, fg_b, 0.9)
            cr.set_line_width(1.25)
            for vis_row, col_start, col_len in segments:
                ux = ox + col_start * cw
                uy = oy + (vis_row + 1) * ch - 1.5
                cr.move_to(ux, uy)
                cr.line_to(ux + col_len * cw, uy)
                cr.stroke()
            # Étiquette noir gras sur jaune sur les premières cellules du lien.
            start_row, start_col, _ = segments[0]
            bx = ox + start_col * cw
            by = oy + start_row * ch
            bw = len(label) * cw
            cr.set_source_rgb(0.96, 0.76, 0.07)
            cr.rectangle(bx, by, bw, ch)
            cr.fill()
            layout = PangoCairo.create_layout(cr)
            layout.set_font_description(font_desc)
            layout.set_text(label, -1)
            cr.set_source_rgb(0.0, 0.0, 0.0)
            cr.move_to(bx, by)
            PangoCairo.show_layout(cr, layout)


class Pane(Gtk.Overlay):
    """Conteneur d'un terminal : barre de défilement en surimpression, et le logo
    en fond tant que le shell est au repos et qu'il reste de la place."""

    __gtype_name__ = "SidettyPane"

    def __init__(self, terminal):
        super().__init__(hexpand=True, vexpand=True)
        self.terminal = terminal
        scroller = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, vscrollbar_policy=Gtk.PolicyType.AUTOMATIC)
        scroller.set_child(terminal)
        self.set_child(scroller)
        self.add_css_class("terminal-pane")
        self.logo = LogoArea(size=56, faded=True)
        self.logo.set_visible(False)
        self.add_overlay(self.logo)
        self.hints_overlay = HintsOverlay(terminal)
        self.add_overlay(self.hints_overlay)
        self._logo_pending = False
        terminal.connect("contents-changed", lambda *_: self._queue_logo())
        terminal.connect("map", lambda *_: self._queue_logo(delay=400))
        terminal.connect("notify::height-request", lambda *_: self._queue_logo())

        self._scroller = scroller
        self._vadj = None
        self._vadj_handlers = []
        self._scroll_badge = Gtk.Button(
            halign=Gtk.Align.END,
            valign=Gtk.Align.START,
            margin_top=8,
            margin_end=14,
            can_focus=False,
            visible=False,
        )
        self._scroll_badge.add_css_class("flat")
        self._scroll_badge.add_css_class("pill")
        self._scroll_badge.add_css_class("scroll-badge")
        self._scroll_badge.connect("clicked", self._on_scroll_badge_clicked)
        self.add_overlay(self._scroll_badge)
        terminal.connect("notify::vadjustment", lambda *_: self._bind_vadjustment())
        self._bind_vadjustment()

        self._search_bar = None
        self._search_entry = None
        self._search_hint = None
        self._closing_search = False
        self._bar_shift = None  # (ajustement, gestionnaire) en attente du défilement de VTE

    def _vadjustment(self):
        return self.terminal.get_vadjustment() or self._scroller.get_vadjustment()

    def _bind_vadjustment(self):
        adj = self._vadjustment()
        if adj is self._vadj:
            return
        if self._vadj is not None:
            for handler_id in self._vadj_handlers:
                self._vadj.disconnect(handler_id)
            self._vadj_handlers = []
        self._vadj = adj
        if adj is not None:
            self._vadj_handlers = [
                adj.connect("value-changed", self._update_scroll_badge),
                adj.connect("changed", self._update_scroll_badge),
            ]
        self._update_scroll_badge()

    def _update_scroll_badge(self, *_args):
        adj = self._vadj
        if adj is None:
            self._scroll_badge.set_visible(False)
            return
        n = scroll_offset_lines(adj.get_upper(), adj.get_page_size(), adj.get_value())
        if n > 0:
            self._scroll_badge.set_label(
                tr_n("↑ {n} ligne · Maj+Fin pour revenir", "↑ {n} lignes · Maj+Fin pour revenir", n)
            )
            self._scroll_badge.set_visible(True)
        else:
            self._scroll_badge.set_visible(False)

    def _on_scroll_badge_clicked(self, *_args):
        adj = self._vadjustment()
        if adj is not None:
            adj.set_value(adj.get_upper() - adj.get_page_size())
        self.terminal.grab_focus()

    # -- recherche dans l'historique ----------------------------------------- #

    def _ensure_search_bar(self):
        if self._search_bar is not None:
            return
        bar = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=8,
            halign=Gtk.Align.FILL,
            valign=Gtk.Align.END,
            visible=False,
        )
        bar.add_css_class("terminal-search-bar")

        label = Gtk.Label(label=tr("Rechercher :"))
        label.add_css_class("terminal-search-label")
        bar.append(label)

        entry = Gtk.Entry(hexpand=True, width_chars=8)
        entry.connect("changed", self._on_search_changed)
        keys = Gtk.EventControllerKey()
        keys.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        keys.connect("key-pressed", self._on_search_key_pressed)
        entry.add_controller(keys)
        bar.append(entry)

        hint = Gtk.Label(
            label=tr("Entrée/↑ précédent · ↓ suivant · Échap fermer"),
            ellipsize=Pango.EllipsizeMode.END,
            xalign=1.0,
        )
        hint.add_css_class("terminal-search-hint")
        hint.add_css_class("dim-label")
        bar.append(hint)

        self._search_bar = bar
        self._search_entry = entry
        self._search_hint = hint
        self.add_overlay(bar)

    def open_search(self):
        self._ensure_search_bar()
        if not self._search_bar.get_visible():
            self._search_bar.set_visible(True)
            if self._search_entry.get_text():
                self._on_search_changed(self._search_entry)
        self._search_entry.grab_focus()
        self._search_entry.set_position(-1)

    def close_search(self):
        self._cancel_bar_shift()
        if self._search_bar is None or not self._search_bar.get_visible():
            return
        self._closing_search = True
        try:
            self._search_bar.set_visible(False)
            self._search_entry.set_text("")
            self._set_search_status(False)
        finally:
            self._closing_search = False
        self.terminal.search_set_regex(None, 0)
        self.terminal.unselect_all()
        self.terminal.grab_focus()

    def _set_search_status(self, not_found):
        if self._search_hint is None:
            return
        if not_found:
            self._search_hint.set_label(tr("Aucun résultat"))
            self._search_hint.remove_css_class("dim-label")
            self._search_hint.add_css_class("error")
        else:
            self._search_hint.set_label(tr("Entrée/↑ précédent · ↓ suivant · Échap fermer"))
            self._search_hint.remove_css_class("error")
            self._search_hint.add_css_class("dim-label")

    def _on_search_changed(self, entry):
        if self._closing_search:
            return
        text = entry.get_text()
        if not text:
            self.terminal.search_set_regex(None, 0)
            self.terminal.unselect_all()
            self._set_search_status(False)
            return
        try:
            escaped = GLib.Regex.escape_string(text, -1)
            regex = Vte.Regex.new_for_search(escaped, -1, search_flags(text))
        except GLib.Error:
            self.terminal.search_set_regex(None, 0)
            self.terminal.unselect_all()
            self._set_search_status(True)
            return
        self.terminal.search_set_regex(regex, 0)
        self.terminal.search_set_wrap_around(True)
        self.terminal.unselect_all()
        before = self._vadj_value()
        found = self.terminal.search_find_previous()
        self._keep_match_above_bar(before)
        self._set_search_status(not found)

    def _search_step(self, previous):
        if self._search_entry is None or not self._search_entry.get_text():
            return
        before = self._vadj_value()
        found = self.terminal.search_find_previous() if previous else self.terminal.search_find_next()
        self._keep_match_above_bar(before)
        self._set_search_status(not found)

    def _vadj_value(self):
        adj = self._vadjustment()
        return adj.get_value() if adj is not None else 0.0

    def _keep_match_above_bar(self, before):
        # Quand VTE fait défiler vers une occurrence, il l'amène au bord bas de la vue, sous la
        # barre de recherche. Il le fait un peu plus tard (à son prochain cycle) : on attend ce
        # défilement, puis on redescend du nombre de lignes que la barre recouvre.
        adj = self._vadjustment()
        if adj is None or self._search_bar is None:
            return
        self._cancel_bar_shift()

        def on_value_changed(a):
            self._cancel_bar_shift()
            if self._search_bar is None or not self._search_bar.get_visible():
                return
            if abs(a.get_value() - before) < 0.5:
                return
            rows = math.ceil(self._search_bar.get_height() / max(1, self.terminal.get_char_height())) or 2

            def shift():
                if self._search_bar is None or not self._search_bar.get_visible():
                    return False
                a.set_value(min(a.get_upper() - a.get_page_size(), a.get_value() + rows))
                return False

            GLib.idle_add(shift)

        token = (adj, adj.connect("value-changed", on_value_changed))
        self._bar_shift = token

        def expire():
            # Pas de défilement dans la seconde : l'occurrence était déjà visible.
            if self._bar_shift is token:
                self._cancel_bar_shift()
            return False

        GLib.timeout_add(1000, expire)

    def _cancel_bar_shift(self):
        pending = self._bar_shift
        if pending is not None:
            adj, handler_id = pending
            self._bar_shift = None
            if adj.handler_is_connected(handler_id):
                adj.disconnect(handler_id)
        return False

    def _scroll_page(self, direction):
        adj = self._vadjustment()
        if adj is None:
            return
        target = page_scroll_target(
            adj.get_lower(),
            adj.get_upper(),
            adj.get_page_size(),
            adj.get_value(),
            direction,
        )
        adj.set_value(target)

    def _on_search_key_pressed(self, _controller, keyval, _keycode, state):
        mods = state & Gtk.accelerator_get_default_mod_mask()
        if mods == (Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SHIFT_MASK) and keyval in (Gdk.KEY_S, Gdk.KEY_s):
            self._search_entry.grab_focus()
            return True
        if mods & (Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK):
            return False
        if keyval == Gdk.KEY_Escape:
            self.close_search()
            return True
        if keyval in (Gdk.KEY_Return, Gdk.KEY_KP_Enter, Gdk.KEY_Up):
            self._search_step(previous=True)
            return True
        if keyval == Gdk.KEY_Down:
            self._search_step(previous=False)
            return True
        if keyval == Gdk.KEY_Page_Up:
            self._scroll_page(-1)
            return True
        if keyval == Gdk.KEY_Page_Down:
            self._scroll_page(1)
            return True
        return False

    def _queue_logo(self, delay=250):
        if not self._logo_pending:
            self._logo_pending = True
            GLib.timeout_add(delay, self._update_logo)

    def _update_logo(self):
        self._logo_pending = False
        term = self.terminal
        if self.get_root() is None or term.has_exited:
            return False
        height = self.get_height()
        logo_h = self.logo.get_content_height()
        visible = False
        if height > logo_h + 40 and term.foreground_process() is None:
            _col, row = term.get_cursor_position()
            used = (row + 1) * term.get_char_height()
            visible = used + 12 < (height - logo_h) / 2
        self.logo.set_visible(visible)
        return False


class TerminalTab(Gtk.Box):
    """Contenu d'un onglet : un terminal, ou un arbre de panneaux divisés."""

    __gtype_name__ = "SidettyTerminalTab"
    __gsignals__ = {
        "empty": (GObject.SignalFlags.RUN_FIRST, None, ()),
        "title-updated": (GObject.SignalFlags.RUN_FIRST, None, ()),
        "activity": (GObject.SignalFlags.RUN_FIRST, None, ()),
        "attention": (GObject.SignalFlags.RUN_FIRST, None, ()),
        "layout-changed": (GObject.SignalFlags.RUN_FIRST, None, ()),
    }

    def __init__(self, factory, cwd=None, custom_name=None, root_spec=None, project_dir=None, initial_input=None):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, hexpand=True, vexpand=True)
        self.factory = factory  # callable(cwd, initial_input=None) -> Terminal
        self.active = None
        self.custom_name = (custom_name or "").strip() or None
        self.force_close = False
        self.closed = False  # onglet déjà fermé : ignorer la sortie tardive des shells
        self.zoomed = []  # widgets masqués par le plein écran d'un panneau
        self._rebalance_id = None
        self._applying_layout = False
        self._resize_save_timer = None
        if root_spec is not None:
            base_dir = project_dir or cwd

            def make_leaf(leaf_cwd, program):
                resolved = session_mod.resolve_cwd(leaf_cwd, base_dir)
                cmd = session_mod.initial_command_for_program(program)
                return Pane(self._new_terminal(resolved, initial_input=cmd))

            def make_split(orientation, ratio, start, end):
                orient = Gtk.Orientation.HORIZONTAL if orientation == "horizontal" else Gtk.Orientation.VERTICAL
                paned = self._make_paned(orient, ratio=ratio)
                paned.set_start_child(start)
                paned.set_end_child(end)
                return paned

            built = session_mod.rebuild_tree(root_spec, make_leaf, make_split)
            if built is not None:
                self.append(built[0])
            else:
                self.append(Pane(self._new_terminal(base_dir)))
        else:
            self.append(Pane(self._new_terminal(cwd, initial_input=initial_input)))

    @classmethod
    def from_session(cls, factory, tab_data, project_dir):
        """Reconstruit un onglet terminal complet (divisions, noms, panneau actif, plein écran)."""
        tab = cls(
            factory,
            cwd=project_dir,
            custom_name=tab_data.get("name"),
            root_spec=tab_data.get("root"),
            project_dir=project_dir,
        )
        leaves = tab.terminals()
        if leaves:
            active_idx = tab_data.get("active_pane", 0)
            active_idx = max(0, min(len(leaves) - 1, active_idx))
            tab.active = leaves[active_idx]
            if len(leaves) > 1:
                if tab_data.get("zoomed"):
                    tab.toggle_zoom()
                else:
                    tab.queue_apply_ratios(focus=tab.active)
        return tab

    def _new_terminal(self, cwd, initial_input=None):
        terminal = self.factory(cwd, initial_input=initial_input) if initial_input else self.factory(cwd)
        terminal.connect("exited", self._on_exited)
        terminal.connect("title-updated", self._on_title_updated)
        terminal.connect("activity", lambda *_: self.emit("activity"))
        terminal.connect("attention", lambda *_: self.emit("attention"))
        focus = Gtk.EventControllerFocus()
        focus.connect("enter", lambda *_: self._set_active(terminal))
        terminal.add_controller(focus)
        terminal.spawn()
        if self.active is None:
            self.active = terminal
        return terminal

    def set_custom_name(self, name):
        cleaned = (name or "").strip() or None
        if cleaned != self.custom_name:
            self.custom_name = cleaned
            self.emit("title-updated")
            return True
        return False

    def _set_active(self, terminal):
        if self.active is not terminal:
            self.active = terminal
            self.emit("title-updated")

    def _on_title_updated(self, terminal):
        if terminal is self.active:
            self.emit("title-updated")

    # -- requêtes -------------------------------------------------------------- #

    def terminals(self):
        found = []

        def walk(widget):
            if isinstance(widget, Pane):
                found.append(widget.terminal)
            elif isinstance(widget, Gtk.Paned):
                walk(widget.get_start_child())
                walk(widget.get_end_child())

        walk(self.get_first_child())
        return found

    def title(self):
        """Titre d'onglet : ○ repos ou ● programme lancé, puis le nom (comme la version terminal)."""
        term = self.active
        if term is None:
            return tr("Terminal")
        symbol = "○" if term.state() == "idle" else "●"
        label = self.custom_name or term.label()
        title = f"{symbol} {label}"
        count = len(self.terminals())
        if count > 1:
            title += f" ⊞{count}"
        if self.zoomed:
            title = f"⛶ {title}"
        return title

    def is_busy(self):
        return self.active is not None and self.active.state() == "busy"

    def running_processes(self):
        return [name for name in (t.foreground_process() for t in self.terminals()) if name]

    def is_terminal_visible(self, terminal):
        return not self.zoomed or terminal is self.active

    def focus_active(self):
        if self.active is not None:
            self.active.grab_focus()
        return False

    def open_search(self):
        if self.active is None:
            return
        pane = self._pane_of(self.active)
        if pane is not None:
            pane.open_search()

    # -- division / fermeture ---------------------------------------------- #

    def _replace(self, old, new):
        parent = old.get_parent()
        if parent is self:
            self.remove(old)
            self.append(new)
        elif isinstance(parent, Gtk.Paned):
            if parent.get_start_child() is old:
                parent.set_start_child(None)
                parent.set_start_child(new)
            else:
                parent.set_end_child(None)
                parent.set_end_child(new)

    def toggle_zoom(self):
        """Plein écran du panneau actif dans l'onglet (et retour)."""
        if self.zoomed:
            self.unzoom()
            return
        if self.active is None or len(self.terminals()) < 2:
            return
        self.cancel_rebalance()
        widget = self._pane_of(self.active)
        while widget is not None and widget is not self:
            parent = widget.get_parent()
            if isinstance(parent, Gtk.Paned):
                self._capture_paned_ratio(parent)
                other = parent.get_end_child() if parent.get_start_child() is widget else parent.get_start_child()
                if other is not None and other.get_visible():
                    other.set_visible(False)
                    self.zoomed.append(other)
            widget = parent
        self.emit("title-updated")
        GLib.idle_add(self.focus_active)

    def unzoom(self, rebalance=True):
        for widget in self.zoomed:
            widget.set_visible(True)
        self.zoomed = []
        if rebalance:
            self.queue_apply_ratios(focus=self.active)
        self.emit("title-updated")

    def _make_paned(self, orientation, ratio=None):
        paned = Gtk.Paned(orientation=orientation, wide_handle=False, hexpand=True, vexpand=True)
        paned.add_css_class("terminal-split")
        paned.set_resize_start_child(True)
        paned.set_resize_end_child(True)
        paned.set_shrink_start_child(False)
        paned.set_shrink_end_child(False)
        if ratio is not None:
            paned._saved_ratio = max(session_mod.MIN_RATIO, min(session_mod.MAX_RATIO, float(ratio)))
        paned.connect("notify::position", self._on_paned_position)
        return paned

    def _capture_paned_ratio(self, paned):
        start, end = paned.get_start_child(), paned.get_end_child()
        if start is None or end is None or not start.get_visible() or not end.get_visible():
            return getattr(paned, "_saved_ratio", 0.5)
        total = paned.get_width() if paned.get_orientation() == Gtk.Orientation.HORIZONTAL else paned.get_height()
        pos = paned.get_position()
        if total > 1 and 0 < pos < total:
            ratio = max(session_mod.MIN_RATIO, min(session_mod.MAX_RATIO, pos / total))
            paned._saved_ratio = ratio
            return ratio
        return getattr(paned, "_saved_ratio", 0.5)

    def _on_paned_position(self, paned, *_args):
        if self._applying_layout or self._rebalance_id is not None or self.zoomed or self.closed:
            return
        start, end = paned.get_start_child(), paned.get_end_child()
        if start is None or end is None or not start.get_visible() or not end.get_visible():
            return
        total = paned.get_width() if paned.get_orientation() == Gtk.Orientation.HORIZONTAL else paned.get_height()
        pos = paned.get_position()
        if total <= 1 or pos <= 0 or pos >= total:
            return
        ratio = max(session_mod.MIN_RATIO, min(session_mod.MAX_RATIO, pos / total))
        prev = getattr(paned, "_saved_ratio", None)
        paned._saved_ratio = ratio
        if prev is not None and abs(ratio - prev) < 0.005:
            return
        if self._resize_save_timer is not None:
            GLib.source_remove(self._resize_save_timer)
        self._resize_save_timer = GLib.timeout_add(300, self._emit_delayed_layout_changed)

    def _emit_delayed_layout_changed(self):
        self._resize_save_timer = None
        if not self.closed and self.get_root() is not None:
            self.emit("layout-changed")
        return False

    def split(self, orientation, terminal=None, cwd=None, initial_input=None):
        if self.zoomed:
            self.unzoom()
        terminal = terminal or self.active
        if terminal is None:
            return None
        pane = self._pane_of(terminal)
        new_terminal = self._new_terminal(cwd or terminal.current_dir(), initial_input=initial_input)
        new_pane = Pane(new_terminal)
        paned = self._make_paned(orientation)
        # Sans cela, GTK rend le focus à l'ancien terminal quand il est réinséré.
        root = self.get_root()
        if root is not None:
            root.set_focus(None)
        self._replace(pane, paned)
        paned.set_start_child(pane)
        paned.set_end_child(new_pane)
        self._set_active(new_terminal)
        self.queue_rebalance(focus=new_terminal)
        return new_terminal

    def attach_right(self, cwd, initial_input, width):
        """Ajoute un terminal en colonne à droite de tout l'onglet, large de `width` pixels (place
        de la colonne d'aperçu qu'il remplace) ; les divisions existantes passent à gauche."""
        if self.zoomed:
            self.unzoom(rebalance=False)
        old_root = self.get_first_child()
        if old_root is None:
            return None

        def capture(widget):
            if isinstance(widget, Gtk.Paned):
                self._capture_paned_ratio(widget)
                capture(widget.get_start_child())
                capture(widget.get_end_child())

        capture(old_root)
        new_terminal = self._new_terminal(cwd, initial_input=initial_input)
        # L'onglet s'élargit de `width` quand l'aperçu se ferme.
        total = max(1, self.get_width()) + width
        paned = self._make_paned(Gtk.Orientation.HORIZONTAL, ratio=(total - width) / total)
        root = self.get_root()
        if root is not None:
            root.set_focus(None)
        self.remove(old_root)
        paned.set_start_child(old_root)
        paned.set_end_child(Pane(new_terminal))
        self.append(paned)
        self._set_active(new_terminal)
        self.queue_apply_ratios(focus=new_terminal)
        self.emit("layout-changed")
        return new_terminal

    # -- tailles égales et proportions mémorisées ---------------------------- #

    def cancel_rebalance(self):
        if self._rebalance_id is not None:
            self.remove_tick_callback(self._rebalance_id)
            self._rebalance_id = None

    @staticmethod
    def _units(widget, orientation):
        """Nombre de panneaux alignés dans `orientation` sous ce widget."""
        if isinstance(widget, Gtk.Paned) and widget.get_orientation() == orientation:
            return TerminalTab._units(widget.get_start_child(), orientation) + TerminalTab._units(
                widget.get_end_child(), orientation
            )
        return 1

    @staticmethod
    def _min_size(widget, orientation):
        """Taille minimale (en px) d'un sous-arbre le long de `orientation`."""
        base = 80 if orientation == Gtk.Orientation.HORIZONTAL else 60
        if isinstance(widget, Gtk.Paned):
            a = TerminalTab._min_size(widget.get_start_child(), orientation)
            b = TerminalTab._min_size(widget.get_end_child(), orientation)
            return (a + b) if widget.get_orientation() == orientation else max(a, b)
        return base

    def _apply_sizes(self, widget, width, height):
        if not isinstance(widget, Gtk.Paned):
            return
        orientation = widget.get_orientation()
        start, end = widget.get_start_child(), widget.get_end_child()
        a, b = self._units(start, orientation), self._units(end, orientation)
        size = width if orientation == Gtk.Orientation.HORIZONTAL else height
        position = round(size * a / (a + b))
        widget._saved_ratio = a / (a + b)
        widget.set_position(position)
        if orientation == Gtk.Orientation.HORIZONTAL:
            self._apply_sizes(start, position, height)
            self._apply_sizes(end, width - position, height)
        else:
            self._apply_sizes(start, width, position)
            self._apply_sizes(end, width, height - position)

    def rebalance(self):
        """Donne la même taille à tous les panneaux d'une même direction
        (trois terminaux côte à côte = un tiers chacun)."""
        width, height = self.get_width(), self.get_height()
        if width <= 1 or height <= 1:
            return False
        self._applying_layout = True
        try:
            self._apply_sizes(self.get_first_child(), width, height)
        finally:
            self._applying_layout = False
        return True

    def _apply_ratios(self, widget, width, height):
        if not isinstance(widget, Gtk.Paned):
            return
        orientation = widget.get_orientation()
        start, end = widget.get_start_child(), widget.get_end_child()
        ratio = getattr(widget, "_saved_ratio", 0.5)
        size = width if orientation == Gtk.Orientation.HORIZONTAL else height
        min_start = self._min_size(start, orientation)
        min_end = self._min_size(end, orientation)
        if size > min_start + min_end:
            position = max(min_start, min(size - min_end, round(size * ratio)))
        else:
            position = round(size * ratio)
        widget.set_position(position)
        if orientation == Gtk.Orientation.HORIZONTAL:
            self._apply_ratios(start, position, height)
            self._apply_ratios(end, max(0, width - position), height)
        else:
            self._apply_ratios(start, width, position)
            self._apply_ratios(end, width, max(0, height - position))

    def queue_rebalance(self, focus=None, passes=6):
        # Un passage par frame : quand un panneau parent change de taille, GTK
        # redistribue proportionnellement la position de ses enfants ; chaque
        # passage fixe donc un niveau de plus, une fois le précédent alloué.
        # Les « tick callbacks » n'arrivent que quand l'onglet est affiché.
        self.cancel_rebalance()
        remaining = passes
        if focus is not None:
            focus.grab_focus()

        def tick(_widget, _clock):
            nonlocal remaining, focus
            if focus is not None and focus.get_mapped():
                if focus is self.active:
                    focus.grab_focus()
                focus = None
            if self.rebalance():
                remaining -= 1
            if remaining > 0:
                return GLib.SOURCE_CONTINUE
            self._rebalance_id = None
            return GLib.SOURCE_REMOVE

        self._rebalance_id = self.add_tick_callback(tick)

    def queue_apply_ratios(self, focus=None, passes=6):
        """Applique les proportions mémorisées sur chaque Gtk.Paned une fois l'onglet alloué."""
        self.cancel_rebalance()
        remaining = passes
        if focus is not None:
            focus.grab_focus()

        def tick(_widget, _clock):
            nonlocal remaining, focus
            if focus is not None and focus.get_mapped():
                if focus is self.active:
                    focus.grab_focus()
                focus = None
            width, height = self.get_width(), self.get_height()
            if width > 1 and height > 1 and not self.zoomed:
                self._applying_layout = True
                try:
                    self._apply_ratios(self.get_first_child(), width, height)
                finally:
                    self._applying_layout = False
                remaining -= 1
            if remaining > 0:
                return GLib.SOURCE_CONTINUE
            self._rebalance_id = None
            return GLib.SOURCE_REMOVE

        self._rebalance_id = self.add_tick_callback(tick)

    @staticmethod
    def _pane_of(terminal):
        widget = terminal.get_parent()
        while widget is not None and not isinstance(widget, Pane):
            widget = widget.get_parent()
        return widget

    def _is_attached(self, terminal):
        pane = self._pane_of(terminal)
        return pane is not None and pane.get_parent() is not None

    def close_terminal(self, terminal):
        if self.zoomed:
            self.unzoom()
        terminal.terminate()
        if not self._is_attached(terminal):
            return  # déjà retiré (le signal de sortie du shell arrive après la fermeture)
        was_active = terminal is self.active
        pane = self._pane_of(terminal)
        parent = pane.get_parent()
        if parent is self:
            self.active = None
            self.emit("empty")
            return
        sibling = parent.get_end_child() if parent.get_start_child() is pane else parent.get_start_child()
        root = self.get_root()
        focus = root.get_focus() if root is not None else None
        pane_had_focus = focus is not None and (focus is pane or focus.is_ancestor(pane))
        active_pane = self._pane_of(self.active) if (not was_active and self.active is not None) else None
        active_had_focus = (
            focus is not None
            and active_pane is not None
            and (focus is active_pane or focus.is_ancestor(active_pane))
        )
        # Sortir le focus du panneau avant de le démonter (sinon GTK avertit).
        if root is not None and pane_had_focus:
            root.set_focus(None)
        parent.set_start_child(None)
        parent.set_end_child(None)
        self._replace(parent, sibling)
        # Si le panneau fermé était actif (ou si l'actif a disparu), le voisin devient actif ;
        # on ne lui donne le focus que si le panneau fermé l'avait (ou si rien n'avait le focus),
        # pour ne pas voler la saisie ailleurs (message de commit, barre latérale, aperçu).
        should_focus = False
        if was_active or self.active is None or not self._is_attached(self.active):
            neighbour = sibling
            while isinstance(neighbour, Gtk.Paned):
                neighbour = neighbour.get_start_child()
            self.active = neighbour.terminal if isinstance(neighbour, Pane) else None
            should_focus = self.active is not None and (pane_had_focus or focus is None)
            if should_focus:
                self.active.grab_focus()
        elif active_had_focus and self.active is not None:
            should_focus = True
            self.active.grab_focus()
        if self.active is not None:
            self.queue_rebalance(focus=self.active if should_focus else None)
            self.emit("title-updated")
            self.emit("layout-changed")

    def _on_exited(self, terminal):
        if self.closed:
            return
        if self._is_attached(terminal):
            if len(self.terminals()) == 1:
                self.force_close = True
            self.close_terminal(terminal)

    def terminate_all(self):
        self.cancel_rebalance()
        if self._resize_save_timer is not None:
            GLib.source_remove(self._resize_save_timer)
            self._resize_save_timer = None
        for terminal in self.terminals():
            terminal.terminate()

    def _neighbour_in_direction(self, dx, dy):
        current = self.active
        if current is None:
            return None
        ok, rect = current.compute_bounds(self)
        if not ok:
            return None
        cx = rect.get_x() + rect.get_width() / 2
        cy = rect.get_y() + rect.get_height() / 2
        best, best_score = None, None
        for terminal in self.terminals():
            if terminal is current:
                continue
            ok, other = terminal.compute_bounds(self)
            if not ok:
                continue
            vx = other.get_x() + other.get_width() / 2 - cx
            vy = other.get_y() + other.get_height() / 2 - cy
            along = vx * dx + vy * dy
            if along <= 0:
                continue
            score = along + 2 * abs(vx * dy - vy * dx)
            if best_score is None or score < best_score:
                best, best_score = terminal, score
        return best

    def focus_direction(self, dx, dy):
        best = self._neighbour_in_direction(dx, dy)
        if best is not None:
            best.grab_focus()
            return True
        return False

    def swap_direction(self, dx, dy):
        """Échange le panneau actif avec son voisin dans la direction donnée sans relancer les shells."""
        neighbour = self._neighbour_in_direction(dx, dy)
        if neighbour is None:
            return False
        pane_a = self._pane_of(self.active)
        pane_b = self._pane_of(neighbour)
        if pane_a is None or pane_b is None or pane_a is pane_b:
            return False
        pa, pb = pane_a.get_parent(), pane_b.get_parent()
        if not isinstance(pa, Gtk.Paned) or not isinstance(pb, Gtk.Paned):
            return False
        self.cancel_rebalance()
        root = self.get_root()
        if root is not None:
            root.set_focus(None)
        self._applying_layout = True
        try:
            if pa is pb:
                pos = pa.get_position()
                a_start = pa.get_start_child() is pane_a
                pa.set_start_child(None)
                pa.set_end_child(None)
                if a_start:
                    pa.set_start_child(pane_b)
                    pa.set_end_child(pane_a)
                else:
                    pa.set_start_child(pane_a)
                    pa.set_end_child(pane_b)
                pa.set_position(pos)
            else:
                pos_a, pos_b = pa.get_position(), pb.get_position()
                a_start = pa.get_start_child() is pane_a
                b_start = pb.get_start_child() is pane_b
                if a_start:
                    pa.set_start_child(None)
                else:
                    pa.set_end_child(None)
                if b_start:
                    pb.set_start_child(None)
                else:
                    pb.set_end_child(None)
                if a_start:
                    pa.set_start_child(pane_b)
                else:
                    pa.set_end_child(pane_b)
                if b_start:
                    pb.set_start_child(pane_a)
                else:
                    pb.set_end_child(pane_a)
                pa.set_position(pos_a)
                pb.set_position(pos_b)
        finally:
            self._applying_layout = False
        GLib.idle_add(self.focus_active)
        self.emit("title-updated")
        return True

    def resize_active(self, orientation, grow):
        """Redimensionne le panneau actif de 10 % dans la division la plus proche selon `orientation`."""
        if self.active is None:
            return False
        self.cancel_rebalance()
        child = self._pane_of(self.active)
        while child is not None and child is not self:
            parent = child.get_parent()
            if isinstance(parent, Gtk.Paned) and parent.get_orientation() == orientation:
                is_start = parent.get_start_child() is child
                total = parent.get_width() if orientation == Gtk.Orientation.HORIZONTAL else parent.get_height()
                min_start = self._min_size(parent.get_start_child(), orientation)
                min_end = self._min_size(parent.get_end_child(), orientation)
                new_pos = session_mod.compute_resize_position(
                    parent.get_position(), total, is_start, grow, min_start, min_end
                )
                if new_pos is None:
                    return False
                self._applying_layout = True
                try:
                    parent.set_position(new_pos)
                    if total > 1:
                        parent._saved_ratio = max(session_mod.MIN_RATIO, min(session_mod.MAX_RATIO, new_pos / total))
                finally:
                    self._applying_layout = False
                return True
            child = parent
        return False

    def snapshot(self):
        """Capture sérialisable de cet onglet (nom, arbre, proportions, dossiers, programmes)."""

        def capture(widget):
            if isinstance(widget, Pane):
                # L'éditeur ouvert à la place de l'aperçu n'est pas gardé pour la prochaine fois.
                if getattr(widget.terminal, "transient", False):
                    return None
                return {
                    "kind": "pane",
                    "cwd": widget.terminal.current_dir(),
                    "program": widget.terminal.foreground_process(),
                }
            if isinstance(widget, Gtk.Paned):
                start = capture(widget.get_start_child())
                end = capture(widget.get_end_child())
                if start is None or end is None:
                    return start or end
                orientation = "horizontal" if widget.get_orientation() == Gtk.Orientation.HORIZONTAL else "vertical"
                return {
                    "kind": "split",
                    "orientation": orientation,
                    "ratio": round(self._capture_paned_ratio(widget), 4),
                    "start": start,
                    "end": end,
                }
            return None

        root = capture(self.get_first_child())
        if root is None:
            return None
        leaves = [t for t in self.terminals() if not getattr(t, "transient", False)]
        active_pane = leaves.index(self.active) if self.active in leaves else 0
        return {
            "name": self.custom_name,
            "active_pane": active_pane,
            "zoomed": bool(self.zoomed) and len(leaves) > 1,
            "root": root,
        }
