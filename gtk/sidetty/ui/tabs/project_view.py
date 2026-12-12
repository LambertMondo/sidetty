"""Zone principale d'un projet : ses onglets de terminaux et de diffs."""

import os
import time

from gi.repository import Adw, Gio, GLib, Gtk

from ...config import session as session_mod
from .agent_view import AgentView
from .diff_view import DiffView
from ...i18n import tr
from ..logo import LogoArea
from .terminal import Terminal, TerminalTab

TAB_SHORTCUTS = (
    Adw.TabViewShortcuts.CONTROL_TAB
    | Adw.TabViewShortcuts.CONTROL_SHIFT_TAB
    | Adw.TabViewShortcuts.CONTROL_PAGE_UP
    | Adw.TabViewShortcuts.CONTROL_PAGE_DOWN
    | Adw.TabViewShortcuts.CONTROL_SHIFT_PAGE_UP
    | Adw.TabViewShortcuts.CONTROL_SHIFT_PAGE_DOWN
    | Adw.TabViewShortcuts.ALT_DIGITS
    | Adw.TabViewShortcuts.ALT_ZERO
)


class ProjectView(Gtk.Box):
    __gtype_name__ = "SidettyProjectView"

    def __init__(self, window, project):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, hexpand=True, vexpand=True)
        self.window = window
        self.project = project
        self.special_pages = {}  # clé -> Adw.TabPage (diffs, commits)

        self.tab_view = Adw.TabView(vexpand=True)
        self.tab_view.set_shortcuts(Adw.TabViewShortcuts.NONE)
        self.tab_view.connect("close-page", self._on_close_page)
        self.tab_view.connect("notify::selected-page", self._on_selected_page)
        self.tab_view.connect("notify::n-pages", self._on_n_pages)
        self.tab_view.connect("page-reordered", lambda *_: self.window.save_state())
        self.tab_view.connect("create-window", lambda *_: None)

        self.tab_bar = Adw.TabBar(view=self.tab_view, autohide=False)
        tab_click = Gtk.GestureClick(button=1)
        tab_click.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        tab_click.connect("pressed", self._on_tab_bar_pressed)
        self.tab_bar.add_controller(tab_click)
        new_button = Gtk.Button(icon_name="tab-new-symbolic", tooltip_text=tr("Nouveau terminal (Ctrl+Maj+T)"))
        new_button.add_css_class("flat")
        new_button.connect("clicked", lambda *_: self.new_tab())
        self.tab_bar.set_end_action_widget(new_button)

        self.pane_mode_banner = Adw.Banner(revealed=False)

        tabs = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        tabs.append(self.tab_bar)
        tabs.append(self.pane_mode_banner)
        tabs.append(self.tab_view)

        empty = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14, valign=Gtk.Align.CENTER)
        empty.append(LogoArea(size=72))
        title = Gtk.Label(label=tr("Aucun terminal ouvert dans {name}", name=project.name))
        title.add_css_class("title-3")
        hint = Gtk.Label(label=tr("Alt+Maj+T : nouveau terminal  ·  Ctrl+Espace ou Alt+Maj+X : commandes"))
        hint.add_css_class("dim-label")
        button = Gtk.Button(label=tr("Nouveau terminal"), halign=Gtk.Align.CENTER)
        button.add_css_class("pill")
        button.add_css_class("suggested-action")
        button.connect("clicked", lambda *_: self.new_tab())
        # Quitter sidetty sans avoir à connaître le raccourci (comme la version terminal).
        quit_button = Gtk.Button(label=tr("Quitter sidetty"), tooltip_text=tr("Alt+Maj+Q"))
        quit_button.add_css_class("pill")
        quit_button.connect("clicked", lambda *_: self.window.close())
        buttons = Gtk.Box(spacing=12, halign=Gtk.Align.CENTER)
        buttons.append(button)
        buttons.append(quit_button)
        for widget in (title, hint, buttons):
            empty.append(widget)

        # État des onglets (repos, programme lancé, au travail) et fin des commandes longues :
        # mis à jour régulièrement, car rien ne signale le lancement ou la fin d'une commande.
        GLib.timeout_add(500, self._refresh_tab_states)

        self.stack = Gtk.Stack(vexpand=True)
        self.stack.add_named(tabs, "tabs")
        self.stack.add_named(empty, "empty")
        self.append(self.stack)

    # -- terminaux --------------------------------------------------------- #

    def _make_terminal(self, cwd, initial_input=None):
        return Terminal(
            cwd,
            self.window.settings,
            self.window.terminal_colors(),
            zoom=self.window.zoom,
            project_path=self.project.path,
            initial_input=initial_input,
        )

    def _attach_tab(self, tab, select=True):
        page = self.tab_view.append(tab)
        page.set_icon(Gio.ThemedIcon.new("utilities-terminal-symbolic"))
        page.set_title(tab.title())
        tab.connect("title-updated", lambda t: self._update_page_title(page, t))
        tab.connect("activity", lambda *_: self.window.on_terminal_activity(self.project, "output"))
        tab.connect("attention", lambda *_: self._on_attention(page))
        tab.connect("layout-changed", self._on_tab_layout_changed)
        # Le dernier shell de l'onglet s'est terminé : on ferme l'onglet, sauf s'il l'est déjà.
        tab.connect("empty", lambda t: None if t.closed else self.tab_view.close_page(page))
        if select:
            self.tab_view.set_selected_page(page)
            GLib.idle_add(tab.focus_active)
        return page

    def new_tab(self, cwd=None, save=True, initial_input=None, custom_name=None):
        tab = TerminalTab(
            self._make_terminal,
            cwd or self.project.path,
            custom_name=custom_name,
            initial_input=initial_input,
        )
        self._attach_tab(tab, select=True)
        if save:
            self.window.save_state()
        return tab

    def spawn_program(self, placement, line, custom_name=None):
        """Lance `line` (tapée puis Entrée) dans un shell neuf du projet (division à droite ou onglet)."""
        cwd = self.project_dir()
        initial_input = f"{line}\r"
        if placement == "split" and self.current_tab() is not None and self.current_terminal() is not None:
            return self.split(Gtk.Orientation.HORIZONTAL, cwd=cwd, initial_input=initial_input)
        tab = self.new_tab(cwd=cwd, initial_input=initial_input, custom_name=custom_name)
        return tab.active

    def spawn_in_preview(self, line, width):
        """Lance `line` (avec `exec`) dans un terminal à la place de l'aperçu : en colonne à droite
        de l'onglet de terminaux courant (large de `width` pixels), ou dans un onglet temporaire si
        l'onglet actif n'est pas un onglet de terminaux. Ce terminal n'est pas gardé dans la session."""
        tab = self.current_tab()
        if tab is not None and self.current_terminal() is not None:
            term = tab.attach_right(self.project_dir(), f"exec {line}\r", width)
        else:
            new_tab = self.new_tab(self.project_dir(), save=False, initial_input=f"exec {line}\r")
            term = new_tab.active
        if term is None:
            return None
        term.transient = True
        return term

    def reveal_terminal(self, terminal):
        """Affiche l'onglet de `terminal`, sort du plein écran d'un autre panneau si besoin, et lui donne le focus."""
        if terminal is None or terminal.has_exited:
            return False
        for i in range(self.tab_view.get_n_pages()):
            page = self.tab_view.get_nth_page(i)
            child = page.get_child()
            if isinstance(child, TerminalTab) and not child.closed and terminal in child.terminals():
                if child.zoomed and child.active is not terminal:
                    child.unzoom()
                child._set_active(terminal)
                self.tab_view.set_selected_page(page)
                terminal.grab_focus()
                GLib.idle_add(child.focus_active)
                return True
        return False

    def show_pane_mode_banner(self, title):
        self.pane_mode_banner.set_title(title)
        self.pane_mode_banner.set_revealed(True)

    def hide_pane_mode_banner(self):
        self.pane_mode_banner.set_revealed(False)

    def _on_tab_layout_changed(self, tab):
        mode = self.window._pane_mode
        if mode is not None and mode["tab"] is tab and len(tab.terminals()) < 2:
            self.window._exit_pane_mode()
        self.window.save_state()

    def _on_tab_bar_pressed(self, gesture, n_press, x, y):
        if n_press != 2:
            return
        picked = self.tab_bar.pick(x, y, Gtk.PickFlags.DEFAULT)
        widget = picked
        in_tab = False
        while widget is not None and widget is not self.tab_bar:
            if isinstance(widget, Gtk.Button):
                return
            if widget.get_css_name() == "tab":
                in_tab = True
            widget = widget.get_parent()
        if not in_tab:
            return
        tab = self.current_tab()
        if tab is not None:
            gesture.set_state(Gtk.EventSequenceState.CLAIMED)
            self.rename_tab(tab)

    def rename_current_tab(self):
        tab = self.current_tab()
        if tab is None:
            self.window.toast(tr("Seuls les onglets de terminal se renomment"))
            return
        self.rename_tab(tab)

    def rename_tab(self, tab):
        dialog = Adw.AlertDialog(heading=tr("Renommer l'onglet"))
        entry = Gtk.Entry(text=tab.custom_name or "", placeholder_text=tr("Nom automatique"))
        dialog.set_extra_child(entry)
        dialog.add_response("cancel", tr("Annuler"))
        dialog.add_response("rename", tr("Renommer"))
        dialog.set_response_appearance("rename", Adw.ResponseAppearance.SUGGESTED)
        dialog.set_default_response("rename")
        dialog.set_close_response("cancel")

        submitted = [False]

        def apply_name():
            if submitted[0]:
                return
            submitted[0] = True
            if tab.set_custom_name(entry.get_text()):
                self.window.save_state()

        def on_activate(_entry):
            apply_name()
            dialog.close()

        def on_response(_dialog, response):
            if response == "rename":
                apply_name()
            GLib.idle_add(self.focus_current)

        entry.connect("activate", on_activate)
        dialog.connect("response", on_response)
        dialog.present(self.window)
        GLib.idle_add(lambda: (entry.grab_focus(), False)[1])

    def move_current_tab(self, delta):
        page = self.tab_view.get_selected_page()
        if page is None:
            return
        moved = self.tab_view.reorder_backward(page) if delta < 0 else self.tab_view.reorder_forward(page)
        if moved:
            self.window.save_state()

    def snapshot_session(self):
        """Capture les onglets terminaux ouverts (ordre, noms, divisions, dossiers, programmes)."""
        selected = self.tab_view.get_selected_page()
        tabs = []
        active_term = 0
        for i in range(self.tab_view.get_n_pages()):
            page = self.tab_view.get_nth_page(i)
            child = page.get_child()
            if isinstance(child, TerminalTab) and not child.closed:
                snap = child.snapshot()
                if snap is None:
                    continue
                if page is selected:
                    active_term = len(tabs)
                tabs.append(snap)
        if tabs:
            active_term = min(active_term, len(tabs) - 1)
        return {"tabs": tabs, "active_tab": active_term}

    def restore_session(self, raw_session):
        """Restaure les onglets terminaux depuis une session sauvegardée ; renvoie True si réussi."""
        data = session_mod.normalize_session(raw_session)
        if data is None:
            return False
        base_dir = self.project_dir()
        pages = []
        for tab_data in data["tabs"]:
            tab = TerminalTab.from_session(self._make_terminal, tab_data, base_dir)
            pages.append((self._attach_tab(tab, select=False), tab))
        if not pages:
            return False
        active_idx = max(0, min(len(pages) - 1, data["active_tab"]))
        page, tab = pages[active_idx]
        self.tab_view.set_selected_page(page)
        GLib.idle_add(tab.focus_active)
        return True

    def _is_terminal_visible(self, page, tab, term):
        return (
            self.window.is_project_visible(self.project)
            and self.tab_view.get_selected_page() is page
            and tab.is_terminal_visible(term)
        )

    def clear_selected_done(self):
        page = self.tab_view.get_selected_page()
        if page is not None:
            page.set_indicator_icon(None)

    def _refresh_tab_states(self):
        if self.get_root() is None:
            return False  # vue fermée
        now = time.monotonic()
        for tab in self.terminal_tabs():
            page = self.tab_view.get_page(tab)
            for term in tab.terminals():
                if term.has_exited:
                    continue
                done = term.cmd_watch.update(term.foreground_process(), now)
                if done is not None and not self._is_terminal_visible(page, tab, term):
                    name, secs = done
                    page.set_indicator_icon(Gio.ThemedIcon.new("emblem-ok-symbolic"))
                    self.window.on_long_command_done(self.project, name, secs)
            title = tab.title()
            if page.get_title() != title:
                page.set_title(title)
            busy = tab.is_busy()
            if page.get_loading() != busy:
                page.set_loading(busy)
        return True

    def _update_page_title(self, page, tab):
        page.set_title(tab.title())
        if tab.active is not None:
            page.set_tooltip(tab.active.current_dir())

    def _on_attention(self, page):
        if self.tab_view.get_selected_page() is not page or not self.window.is_project_visible(self.project):
            page.set_needs_attention(True)
        self.window.on_terminal_activity(self.project, "bell")

    def current_tab(self):
        page = self.tab_view.get_selected_page()
        child = page.get_child() if page else None
        return child if isinstance(child, TerminalTab) else None

    def current_terminal(self):
        tab = self.current_tab()
        return tab.active if tab else None

    def terminal_tabs(self):
        tabs = []
        for i in range(self.tab_view.get_n_pages()):
            child = self.tab_view.get_nth_page(i).get_child()
            if isinstance(child, TerminalTab):
                tabs.append(child)
        return tabs

    def terminals(self):
        return [t for tab in self.terminal_tabs() for t in tab.terminals()]

    def running_processes(self):
        return [name for tab in self.terminal_tabs() for name in tab.running_processes()]

    def terminate_all(self):
        for tab in self.terminal_tabs():
            tab.terminate_all()
        for page in list(self.special_pages.values()):
            child = page.get_child()
            if isinstance(child, AgentView):
                child.stop()

    def close_all_terminals(self):
        """Ferme tous les onglets de terminal du projet sans demander confirmation (déjà confirmé)."""
        pages = []
        for i in range(self.tab_view.get_n_pages()):
            page = self.tab_view.get_nth_page(i)
            child = page.get_child()
            if isinstance(child, TerminalTab):
                pages.append((page, child))
        for page, tab in pages:
            tab.force_close = True
            self.tab_view.close_page(page)

    def split(self, orientation, cwd=None, initial_input=None):
        tab = self.current_tab()
        if tab is None:
            new_tab = self.new_tab(cwd=cwd, initial_input=initial_input)
            return new_tab.active
        terminal = tab.split(orientation, cwd=cwd, initial_input=initial_input)
        self.window.save_state()
        return terminal

    def toggle_zoom(self):
        tab = self.current_tab()
        if tab is not None:
            tab.toggle_zoom()
            if not tab.zoomed and self.window.active is self.project:
                self.clear_selected_done()
            self.window.save_state()

    def equalize(self):
        tab = self.current_tab()
        if tab is not None:
            if tab.zoomed:
                tab.unzoom(rebalance=False)
            tab.queue_rebalance(focus=tab.active)
            self.window.save_state()

    def open_search(self):
        tab = self.current_tab()
        if tab is not None:
            tab.open_search()

    def close_current_tab(self):
        page = self.tab_view.get_selected_page()
        if page is not None:
            self.tab_view.close_page(page)

    def close_current_pane(self):
        page = self.tab_view.get_selected_page()
        if page is None:
            return
        child = page.get_child()
        if isinstance(child, TerminalTab) and child.active is not None and len(child.terminals()) > 1:
            target = child.active

            def do_close(t=target, tab=child):
                tab.close_terminal(t)
                if self.project.preview_editor is t:
                    self.window._on_preview_editor_exited(self.project, t)

            name = target.foreground_process()
            if name:
                self.window.confirm(
                    tr("Fermer ce terminal ?"),
                    tr("« {name} » est encore en cours d'exécution dans ce terminal.", name=name),
                    tr("Fermer"),
                    do_close,
                )
            else:
                do_close()
        else:
            self.tab_view.close_page(page)

    def focus_current(self):
        page = self.tab_view.get_selected_page()
        child = page.get_child() if page else None
        if isinstance(child, TerminalTab):
            child.focus_active()
        elif isinstance(child, (AgentView, DiffView)):
            child.focus_view()
        return False

    def set_active(self, active):
        self.tab_view.set_shortcuts(TAB_SHORTCUTS if active else Adw.TabViewShortcuts.NONE)
        if active:
            self.clear_selected_done()

    # -- diffs et commits -------------------------------------------------- #

    def open_document(self, key, title, subtitle, loader, icon="document-edit-symbolic", on_edit=None):
        page = self.special_pages.get(key)
        if page is not None:
            child = page.get_child()
            child.on_edit = on_edit
            child.reload()
            self.tab_view.set_selected_page(page)
            return
        view = DiffView(loader, subtitle, on_edit=on_edit, window=self.window)
        page = self.tab_view.append(view)
        page.set_title(title)
        page.set_tooltip(subtitle)
        page.set_icon(Gio.ThemedIcon.new(icon))
        view.page_key = key
        self.special_pages[key] = page
        self.tab_view.set_selected_page(page)

    def open_agent(self, agent):
        key = f"agent:{agent.key}"
        page = self.special_pages.get(key)
        if page is not None:
            child = page.get_child()
            if isinstance(child, AgentView):
                child.update_agent(agent)
            self.tab_view.set_selected_page(page)
            return
        view = AgentView(agent, dark=self.window.is_dark(), on_stop=self.window.request_stop_agent)
        page = self.tab_view.append(view)
        page.set_title(f"◆ {agent.name}")
        page.set_tooltip(agent.name)
        page.set_icon(Gio.ThemedIcon.new("system-run-symbolic"))
        self.special_pages[key] = page
        self.tab_view.set_selected_page(page)

    def apply_theme(self, dark):
        for page in list(self.special_pages.values()):
            child = page.get_child()
            if isinstance(child, (AgentView, DiffView)):
                child.apply_theme(dark)

    def refresh_agents(self, agents_list):
        by_key = {f"agent:{a.key}": a for a in agents_list}
        for key, page in list(self.special_pages.items()):
            child = page.get_child()
            if isinstance(child, AgentView) and key in by_key:
                child.update_agent(by_key[key])

    # -- signaux ----------------------------------------------------------- #

    def _on_close_page(self, view, page):
        self.window._exit_pane_mode()
        child = page.get_child()
        was_term = isinstance(child, TerminalTab)
        if was_term and not child.force_close:
            running = child.running_processes()
            if running:
                names = ", ".join(sorted(set(running)))

                def confirmed():
                    preview_ed = (
                        self.project.preview_editor
                        if self.project.preview_editor in child.terminals()
                        else None
                    )
                    child.force_close = True
                    child.closed = True
                    child.terminate_all()
                    view.close_page_finish(page, True)
                    if preview_ed is not None:
                        self.window._on_preview_editor_exited(self.project, preview_ed)
                    self.window.save_state()

                self.window.confirm(
                    tr("Fermer cet onglet ?"),
                    tr("Toujours en cours d'exécution : {list}.", list=names),
                    tr("Fermer"),
                    confirmed,
                    on_cancel=lambda: view.close_page_finish(page, False),
                )
                return True
            preview_ed = (
                self.project.preview_editor
                if self.project.preview_editor in child.terminals()
                else None
            )
            child.closed = True
            child.terminate_all()
        elif was_term:
            preview_ed = (
                self.project.preview_editor
                if self.project.preview_editor in child.terminals()
                else None
            )
            child.closed = True
            child.terminate_all()
        elif isinstance(child, DiffView):
            preview_ed = None
            self.special_pages.pop(getattr(child, "page_key", None), None)
        elif isinstance(child, AgentView):
            preview_ed = None
            child.stop()
            self.special_pages.pop(getattr(child, "page_key", None), None)
        else:
            preview_ed = None
        view.close_page_finish(page, True)
        if preview_ed is not None:
            self.window._on_preview_editor_exited(self.project, preview_ed)
        if was_term:
            self.window.save_state()
        return True

    def _on_selected_page(self, *_args):
        self.window._exit_pane_mode()
        page = self.tab_view.get_selected_page()
        if page is None:
            return
        page.set_needs_attention(False)
        if self.window.active is self.project:
            page.set_indicator_icon(None)
        child = page.get_child()
        if isinstance(child, TerminalTab):
            GLib.idle_add(child.focus_active)
        elif isinstance(child, (AgentView, DiffView)):
            GLib.idle_add(child.focus_view)

    def _on_n_pages(self, *_args):
        self.stack.set_visible_child_name("tabs" if self.tab_view.get_n_pages() else "empty")

    def project_dir(self):
        return self.project.path if os.path.isdir(self.project.path) else os.path.expanduser("~")
