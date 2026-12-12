"""Carré « Agents » dans la barre latérale (entre Projets et Git)."""

import time

from gi.repository import Gtk, Pango

from ... import agents as agent_mod
from ...i18n import tr
from ...util import clear_box, safe_text, shorten_home

STATE_SYMBOLS = {
    "succeeded": ("✓", "agent-state-ok"),
    "failed": ("✗", "agent-state-err"),
    "cancelled": ("■", "agent-state-warn"),
    "interrupted": ("?", "agent-state-warn"),
    "stale": ("?", "agent-state-warn"),
}


class AgentRow(Gtk.ListBoxRow):
    __gtype_name__ = "SidettyAgentRow"

    def __init__(self, agent, now):
        super().__init__()
        self.agent = agent
        self.add_css_class("change-row")
        self.add_css_class("agent-row")

        box = Gtk.Box(spacing=6, margin_start=8, margin_end=6, margin_top=2, margin_bottom=2)
        if agent.is_active:
            spinner = Gtk.Spinner(spinning=True)
            spinner.set_size_request(14, 14)
            box.append(spinner)
        else:
            sym, css = STATE_SYMBOLS.get(agent.state, ("?", "agent-state-warn"))
            icon = Gtk.Label(label=sym, width_chars=1)
            icon.add_css_class("agent-state")
            icon.add_css_class(css)
            box.append(icon)

        name = Gtk.Label(label=safe_text(agent.name), xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        box.append(name)

        if agent.tool:
            tool = Gtk.Label(label=safe_text(agent.tool))
            tool.add_css_class("dim-label")
            tool.add_css_class("caption")
            box.append(tool)

        self.duration_label = Gtk.Label(label=agent_mod.format_duration(agent.duration_secs(now)))
        self.duration_label.add_css_class("dim-label")
        self.duration_label.add_css_class("caption")
        box.append(self.duration_label)

        self.set_child(box)
        self._update_tooltip(now)

    def _update_tooltip(self, now):
        agent = self.agent
        tip_parts = [safe_text(agent.name)]
        if agent.tool:
            tool = safe_text(agent.tool)
            tip_parts.append(f"{tool} ({safe_text(agent.agent_type)})" if agent.agent_type else tool)
        if agent.model:
            tip_parts.append(safe_text(agent.model))
        tip_parts.append(agent_mod.state_label(agent, now))
        if agent.cwd:
            tip_parts.append(safe_text(shorten_home(agent.cwd)))
        self.set_tooltip_text(" · ".join(tip_parts))

    def update(self, agent, now):
        self.agent = agent
        self.duration_label.set_label(agent_mod.format_duration(agent.duration_secs(now)))
        self._update_tooltip(now)


class AgentsPanel(Gtk.Box):
    __gtype_name__ = "SidettyAgentsPanel"

    def __init__(self, window):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, visible=False)
        self.window = window
        self.visible_agents = []
        self._separator = None

        self._rows = []
        self._row_sig = []
        self._collapsed = False
        self._active_n = 0

        header = Gtk.Box(spacing=4)
        header.add_css_class("section-header")
        self.toggle_btn = Gtk.Button(hexpand=True)
        self.toggle_btn.add_css_class("flat")
        self.toggle_btn.add_css_class("card-header-toggle")
        toggle_box = Gtk.Box(spacing=4)
        self.chevron = Gtk.Label(label="▾")
        self.chevron.add_css_class("card-chevron")
        self.title = Gtk.Label(label=tr("AGENTS"), xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        self.title.add_css_class("section-title")
        toggle_box.append(self.chevron)
        toggle_box.append(self.title)
        self.toggle_btn.set_child(toggle_box)
        self.toggle_btn.connect("clicked", lambda *_: window.toggle_card("agents"))

        self.count = Gtk.Label(valign=Gtk.Align.CENTER, visible=False, margin_end=4)
        self.count.add_css_class("count-badge")
        header.append(self.toggle_btn)
        header.append(self.count)

        self.list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.list.set_activate_on_single_click(True)
        self.list.add_css_class("change-list")
        self.list.add_css_class("agents-list")
        self.list.connect("row-activated", self._on_row_activated)

        self.scroller = Gtk.ScrolledWindow(
            hscrollbar_policy=Gtk.PolicyType.NEVER,
            propagate_natural_height=True,
            max_content_height=165,
        )
        self.scroller.set_child(self.list)

        self.append(header)
        self.append(self.scroller)

    def _refresh_header(self):
        self.chevron.set_label("▸" if self._collapsed else "▾")
        if self._collapsed:
            self.title.set_label(tr("Agents ({n})", n=len(self.visible_agents)))
            self.count.set_visible(False)
        else:
            self.title.set_label(tr("AGENTS"))
            self.count.set_visible(self._active_n > 0)
            if self._active_n > 0:
                self.count.set_label(str(self._active_n))

    def set_collapsed(self, collapsed):
        self._collapsed = bool(collapsed)
        self.scroller.set_visible(not self._collapsed)
        self._refresh_header()

    def bind_separator(self, separator):
        self._separator = separator
        separator.set_visible(self.get_visible())

    def set_panel_visible(self, visible):
        self.set_visible(visible)
        if self._separator is not None:
            self._separator.set_visible(visible)

    def update(self, project):
        if project is None or not self.window.settings.get("agents", True):
            self.visible_agents = []
            self._active_n = 0
            self._rows = []
            self._row_sig = []
            clear_box(self.list)
            self.set_panel_visible(False)
            return
        now = int(time.time())
        items = agent_mod.panel_agents(project.agents, project.last_active_agent, now)
        self.visible_agents = items
        if not items:
            self._active_n = 0
            self._rows = []
            self._row_sig = []
            clear_box(self.list)
            self.set_panel_visible(False)
            return

        self._active_n = agent_mod.active_count(project.agents)
        self._refresh_header()

        sig = [(a.key, a.state, a.name, a.tool) for a in items]
        if sig == self._row_sig and len(self._rows) == len(items):
            for row, agent in zip(self._rows, items):
                row.update(agent, now)
        else:
            focused_key = None
            had_focus = False
            for row in self._rows:
                if row.has_focus() or row.is_focus():
                    had_focus = True
                    focused_key = row.agent.key
                    break
            clear_box(self.list)
            self._rows = []
            self._row_sig = sig
            target_focus = None
            for agent in items:
                row = AgentRow(agent, now)
                self.list.append(row)
                self._rows.append(row)
                if had_focus and agent.key == focused_key:
                    target_focus = row
            if had_focus:
                (target_focus or self._rows[0]).grab_focus()
        self.set_panel_visible(True)

    def focus_list(self):
        row = self.list.get_row_at_index(0)
        if row is not None:
            row.grab_focus()

    def _on_row_activated(self, _listbox, row):
        if isinstance(row, AgentRow):
            self.window.open_agent(row.agent)
