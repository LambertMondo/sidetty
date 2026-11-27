"""Onglet de suivi en direct du journal d'un agent."""

import time

from gi.repository import GLib, Gtk, Pango

from . import agents as agent_mod
from .util import run_async

POLL_INTERVAL_MS = 350
# Lignes gardées par onglet d'agent (comme la version terminal).
MAX_LINES = 20_000


class AgentView(Gtk.Box):
    __gtype_name__ = "SidettyAgentView"

    def __init__(self, agent):
        super().__init__(orientation=Gtk.Orientation.VERTICAL)
        self.agent = agent
        self.page_key = f"agent:{agent.key}"
        self._tailer = agent_mod.LogTailer(agent.log_path, agent.log_format)
        self._inflight = False
        self._stopped = False
        self._end_appended = False
        self._follow = True
        self._updating_scroll = False

        bar = Gtk.Box(spacing=6)
        bar.add_css_class("diff-toolbar")
        self.subtitle = Gtk.Label(xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        self.subtitle.add_css_class("dim-label")
        self.subtitle.add_css_class("caption")
        self.spinner = Gtk.Spinner()
        bar.append(self.subtitle)
        bar.append(self.spinner)

        self.buffer = Gtk.TextBuffer()
        table = self.buffer.get_tag_table()
        for name, props in {
            "prompt": {"weight": Pango.Weight.BOLD, "foreground": "#3584e4"},
            "thinking": {"foreground": "#8a8a90", "style": Pango.Style.ITALIC},
            "tool": {"foreground": "#e5a50a", "weight": Pango.Weight.BOLD},
            "result": {"foreground": "#8a8a90"},
            "error": {"foreground": "#e01b24"},
            "end-ok": {"foreground": "#26a269", "weight": Pango.Weight.BOLD},
            "end-err": {"foreground": "#e01b24", "weight": Pango.Weight.BOLD},
            "end-warn": {"foreground": "#e5a50a", "weight": Pango.Weight.BOLD},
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
            wrap_mode=Gtk.WrapMode.WORD_CHAR,
            top_margin=6,
            bottom_margin=24,
            left_margin=8,
            right_margin=12,
        )
        self.view.add_css_class("diff-view")
        self.view.add_css_class("agent-view")

        self.scroller = Gtk.ScrolledWindow(hexpand=True, vexpand=True)
        self.scroller.set_child(self.view)
        self._vadj = self.scroller.get_vadjustment()
        self._vadj.connect("value-changed", self._on_scroll_changed)

        self.append(bar)
        self.append(self.scroller)

        self._refresh_header()
        self._poll_once()
        self._timer_id = GLib.timeout_add(POLL_INTERVAL_MS, self._on_tick)

    def _refresh_header(self):
        now = int(time.time())
        agent = self.agent
        parts = []
        if agent.tool:
            parts.append(f"{agent.tool} ({agent.agent_type})" if agent.agent_type else agent.tool)
        if agent.model:
            parts.append(agent.model)
        parts.append(agent_mod.state_label(agent, now))
        parts.append(agent_mod.format_duration(agent.duration_secs(now)))
        self.subtitle.set_label(" · ".join(parts))
        if agent.is_active:
            self.spinner.start()
        else:
            self.spinner.stop()

    def update_agent(self, agent):
        self.agent = agent
        self._refresh_header()
        if not agent.is_active and not self._end_appended:
            self._poll_once()

    def stop(self):
        self._stopped = True
        if self._timer_id:
            GLib.source_remove(self._timer_id)
            self._timer_id = 0

    def _on_tick(self):
        if self._stopped or self.get_root() is None:
            self._timer_id = 0
            return False
        self._refresh_header()
        if self.agent.is_active or not self._tailer.initialized or not self._end_appended:
            self._poll_once()
        return True

    def _poll_once(self):
        if self._inflight or self._stopped:
            return
        self._inflight = True
        agent_snapshot = self.agent
        eof_flush = not agent_snapshot.is_active
        need_end = (not agent_snapshot.is_active) and (not self._end_appended)

        def work():
            lines = self._tailer.read_next(eof_flush=eof_flush)
            end = agent_mod.end_line(agent_snapshot, int(time.time())) if need_end else None
            return lines, end

        def done(result, error):
            self._inflight = False
            if self._stopped or error is not None or result is None:
                return
            lines, end = result
            if end is not None and not self._end_appended:
                lines = list(lines) + [end]
                self._end_appended = True
            if lines:
                self._append_lines(lines)

        run_async(work, done)

    def _tag_for_line(self, line):
        if line.kind == "text":
            return None
        if line.kind == "end":
            if self.agent.state == "succeeded":
                return "end-ok"
            if self.agent.state == "failed":
                return "end-err"
            return "end-warn"
        return line.kind

    def _append_lines(self, lines):
        buf = self.buffer
        for line in lines:
            end_iter = buf.get_end_iter()
            offset = end_iter.get_offset()
            buf.insert(end_iter, line.text + "\n")
            tag = self._tag_for_line(line)
            if tag:
                buf.apply_tag_by_name(tag, buf.get_iter_at_offset(offset), buf.get_end_iter())
        # Mémoire bornée : au-delà de MAX_LINES, les lignes les plus anciennes sont retirées.
        extra = buf.get_line_count() - MAX_LINES
        if extra > 0:
            _ok, cut = buf.get_iter_at_line(extra)
            buf.delete(buf.get_start_iter(), cut)
        if self._follow:
            GLib.idle_add(self._scroll_to_bottom)

    def _scroll_to_bottom(self):
        if self._stopped or not self._follow:
            return False
        self._updating_scroll = True
        upper = self._vadj.get_upper()
        page = self._vadj.get_page_size()
        self._vadj.set_value(max(0.0, upper - page))
        self._updating_scroll = False
        return False

    def _on_scroll_changed(self, adj):
        if self._updating_scroll:
            return
        at_bottom = adj.get_value() + adj.get_page_size() >= adj.get_upper() - 24.0
        self._follow = at_bottom
