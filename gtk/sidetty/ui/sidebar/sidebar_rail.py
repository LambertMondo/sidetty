"""Rail fin de la barre latérale repliée (projets, agents actifs, état git)."""

import time

from gi.repository import GLib, Gtk

from ... import agents as agent_mod
from ...git import display_ref
from ...git import worktree as worktree_mod
from ...i18n import tr, tr_n
from .projects_panel import ACTIVITY_CLASSES, most_urgent_activity
from .sidebar_logic import git_changes_badge, max_rail_projects, project_initial, visible_project_indices
from ...util import clear_box, safe_text


class _RailProjectButton(Gtk.Button):
    """Un dépôt du rail ; ses worktrees y comptent (projet actif, activité, agents)."""

    __gtype_name__ = "SidettyRailProjectButton"

    def __init__(self, members, window):
        super().__init__(halign=Gtk.Align.CENTER, focusable=False)
        self.members = members
        self.project = members[0]
        self.window = window
        project = self.project
        self.add_css_class("flat")
        self.add_css_class("rail-project-btn")

        overlay = Gtk.Overlay()
        self.badge = Gtk.Label(
            label=project_initial(project.name),
            halign=Gtk.Align.CENTER,
            valign=Gtk.Align.CENTER,
        )
        self.badge.add_css_class("rail-project-badge")
        overlay.set_child(self.badge)

        self.dot = Gtk.Box(halign=Gtk.Align.END, valign=Gtk.Align.END, visible=False)
        self.dot.add_css_class("activity-dot")
        self.dot.add_css_class("rail-activity-dot")
        overlay.add_overlay(self.dot)

        self.set_child(overlay)
        self.connect("clicked", lambda *_: self._activate())
        self.refresh()

    def _activate(self):
        # Le worktree actif reste actif ; sinon, le dépôt.
        if self.window.active not in self.members:
            self.window.activate_project(self.project)

    def refresh(self):
        project = self.project
        is_active = self.window.active in self.members
        active_agents = sum(getattr(p, "active_agents", 0) for p in self.members)

        self.badge.set_label(project_initial(project.name))
        if is_active:
            self.badge.add_css_class("rail-project-active")
        else:
            self.badge.remove_css_class("rail-project-active")
        if not is_active and active_agents > 0:
            self.badge.add_css_class("rail-project-agents")
        else:
            self.badge.remove_css_class("rail-project-agents")

        for css, _tip in ACTIVITY_CLASSES.values():
            self.dot.remove_css_class(css)
        activity = ACTIVITY_CLASSES.get(most_urgent_activity(self.members))
        self.dot.set_visible(activity is not None)
        if activity:
            self.dot.add_css_class(activity[0])

        # Infobulle : nom du projet (et du worktree actif) et son état (branche, modifications,
        # agents, activité).
        shown = self.window.active if is_active else project
        parts = [safe_text(project.name)]
        if shown is not project:
            parts[0] += " · " + safe_text(shown.name)
        st = shown.status
        if shown.repo.discovered:
            if not shown.repo.is_repo:
                parts.append(tr("pas de dépôt git"))
            elif st is not None:
                if st.detached:
                    parts.append(tr("HEAD détachée · {sha}", sha=st.oid[:7] if st.oid else ""))
                elif st.branch:
                    parts.append(display_ref(st.branch))
                if st.total > 0:
                    parts.append(tr_n("{n} fichier modifié", "{n} fichiers modifiés", st.total))
        if active_agents > 0:
            parts.append(tr_n("{n} agent actif", "{n} agents actifs", active_agents))
        if activity:
            _css, tip = activity
            parts.append(tr(tip))
        self.set_tooltip_text(" · ".join(parts))


class SidebarRail(Gtk.Box):
    """Colonne étroite (~44 px) affichée lorsque la barre latérale est repliée en rail."""

    __gtype_name__ = "SidettySidebarRail"

    def __init__(self, window):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, spacing=4, hexpand=False, vexpand=True, can_focus=False)
        self.window = window
        self._project_buttons = {}
        self._project_order = []
        self._groups = []
        self._max_rows = None
        self._pending_visibility = False

        self.add_css_class("sidebar-rail")
        self.set_size_request(44, -1)

        self.expand_btn = Gtk.Button(
            icon_name="sidebar-show-symbolic",
            tooltip_text=tr("Déplier la barre latérale (Alt+Maj+B)"),
            halign=Gtk.Align.CENTER,
            focusable=False,
        )
        self.expand_btn.add_css_class("flat")
        self.expand_btn.add_css_class("rail-button")
        self.expand_btn.connect("clicked", lambda *_: window.set_sidebar_collapsed(False))
        self.append(self.expand_btn)

        self.projects_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4, halign=Gtk.Align.CENTER)
        self.append(self.projects_box)

        self.separator = Gtk.Separator(
            orientation=Gtk.Orientation.HORIZONTAL,
            margin_start=6,
            margin_end=6,
            margin_top=2,
            margin_bottom=2,
            visible=False,
        )
        self.append(self.separator)

        self.agents_btn = Gtk.Button(halign=Gtk.Align.CENTER, focusable=False, visible=False)
        self.agents_btn.add_css_class("flat")
        self.agents_btn.add_css_class("rail-button")
        self.agents_btn.add_css_class("rail-agents-btn")
        agents_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1, halign=Gtk.Align.CENTER)
        self.agents_spinner = Gtk.Spinner(spinning=False, visible=False)
        self.agents_spinner.set_size_request(14, 14)
        self.agents_icon = Gtk.Image(icon_name="emblem-system-symbolic", visible=False)
        self.agents_count = Gtk.Label(halign=Gtk.Align.CENTER)
        self.agents_count.add_css_class("rail-count")
        agents_box.append(self.agents_spinner)
        agents_box.append(self.agents_icon)
        agents_box.append(self.agents_count)
        self.agents_btn.set_child(agents_box)
        self.agents_btn.connect("clicked", lambda *_: window.expand_and_focus_agents())
        self.append(self.agents_btn)

        self.git_btn = Gtk.Button(halign=Gtk.Align.CENTER, focusable=False, visible=False)
        self.git_btn.add_css_class("flat")
        self.git_btn.add_css_class("rail-button")
        self.git_btn.add_css_class("rail-git-btn")
        self.git_label = Gtk.Label(halign=Gtk.Align.CENTER)
        self.git_label.add_css_class("rail-git-label")
        self.git_btn.set_child(self.git_label)
        self.git_btn.connect("clicked", lambda *_: window.expand_and_focus_git())
        self.append(self.git_btn)

    def do_size_allocate(self, width, height, baseline):
        Gtk.Box.do_size_allocate(self, width, height, baseline)
        new_max = max_rail_projects(height, self.agents_btn.get_visible(), self.git_btn.get_visible())
        if new_max != self._max_rows:
            self._max_rows = new_max
            if not self._pending_visibility:
                self._pending_visibility = True
                GLib.idle_add(self._apply_visible_projects_idle)

    def _apply_visible_projects_idle(self):
        self._pending_visibility = False
        self._apply_visible_projects()
        return False

    def _apply_visible_projects(self):
        groups = self._groups
        total = len(groups)
        if total == 0:
            return
        active = self.window.active
        active_idx = next((i for i, members in enumerate(groups) if active in members), None)
        limit = total if self._max_rows is None else self._max_rows
        shown = set(visible_project_indices(total, active_idx, limit))
        for i, members in enumerate(groups):
            btn = self._project_buttons.get(members[0].path)
            if btn is not None:
                btn.set_visible(i in shown)

    def refresh(self):
        """Met à jour les projets, l'indicateur agents et l'indicateur git du rail."""
        projects = self.window.projects
        # Une ligne par dépôt : ses worktrees n'ont pas la leur.
        pairs = [(p.path, p.worktree_of) for p in projects]
        self._groups = [[projects[i] for i in group] for group in worktree_mod.rail_groups(pairs)]
        order = [tuple(p.path for p in members) for members in self._groups]
        if order != self._project_order:
            clear_box(self.projects_box)
            self._project_buttons = {}
            self._project_order = order
            for members in self._groups:
                btn = _RailProjectButton(members, self.window)
                self._project_buttons[members[0].path] = btn
                self.projects_box.append(btn)
        else:
            for members in self._groups:
                btn = self._project_buttons.get(members[0].path)
                if btn is not None:
                    btn.members = members
                    btn.refresh()

        active = self.window.active
        # Agents visibles pour le projet actif.
        visible_agents = []
        active_n = 0
        if active is not None and self.window.settings.get("agents", True):
            now = int(time.time())
            visible_agents = agent_mod.panel_agents(active.agents, active.last_active_agent, now)
            active_n = agent_mod.active_count(active.agents)

        show_agents = bool(visible_agents)
        self.agents_btn.set_visible(show_agents)
        if show_agents:
            running = active_n > 0
            count = active_n if running else len(visible_agents)
            self.agents_spinner.set_visible(running)
            self.agents_spinner.set_spinning(running)
            self.agents_icon.set_visible(not running)
            self.agents_count.set_label(str(count) if count <= 9 else "9+")
            if running:
                self.agents_btn.add_css_class("rail-agents-running")
                self.agents_btn.set_tooltip_text(tr_n("{n} agent actif", "{n} agents actifs", active_n))
            else:
                self.agents_btn.remove_css_class("rail-agents-running")
                self.agents_btn.set_tooltip_text(tr("Agents ({n})", n=len(visible_agents)))
        else:
            self.agents_spinner.set_spinning(False)

        # Git du projet actif (uniquement si c'est un dépôt).
        show_git = active is not None and active.repo.discovered and active.repo.is_repo
        self.git_btn.set_visible(show_git)
        if show_git:
            st = active.status
            total = st.total if st is not None else 0
            self.git_label.set_label(git_changes_badge(total))
            if total > 0:
                self.git_label.add_css_class("rail-git-dirty")
                self.git_label.remove_css_class("dim-label")
            else:
                self.git_label.remove_css_class("rail-git-dirty")
                self.git_label.add_css_class("dim-label")
            tip_parts = ["Git"]
            if st is not None:
                if st.detached:
                    tip_parts.append(tr("HEAD détachée · {sha}", sha=st.oid[:7] if st.oid else ""))
                elif st.branch:
                    tip_parts.append(display_ref(st.branch))
            if total > 0:
                tip_parts.append(tr_n("{n} fichier modifié", "{n} fichiers modifiés", total))
            else:
                tip_parts.append(tr("Aucune modification"))
            self.git_btn.set_tooltip_text(" · ".join(tip_parts))

        self.separator.set_visible(show_agents or show_git)
        self._apply_visible_projects()
