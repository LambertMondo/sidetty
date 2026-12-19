"""Onglet de suivi en direct d'un agent : vue « discussion » avec rendu Markdown."""

import time

from gi.repository import Gdk, GLib, Gtk, Pango

from ... import agents as agent_mod
from ...text import markdown as md_mod
from . import md_view
from ...i18n import tr, tr_n
from ...util import run_async, safe_text

POLL_INTERVAL_MS = 350


class AgentView(Gtk.Box):
    __gtype_name__ = "SidettyAgentView"

    def __init__(self, agent, *, dark: bool = False, brain_dir=None, on_stop=None):
        super().__init__(orientation=Gtk.Orientation.VERTICAL)
        self.agent = agent
        self.page_key = f"agent:{agent.key}"
        self._on_stop = on_stop
        self._tailer = agent_mod.LogTailer(agent, brain_dir=brain_dir)
        self._entries: list[agent_mod.LogEntry] = []
        self._entry_marks: list[Gtk.TextMark | None] = []
        self._landmark_marks: list[Gtk.TextMark] = []
        self._prompts_expanded = False
        self._compact = False
        self._inflight = False
        self._stopped = False
        self._was_rooted = False
        self._end_appended = False
        self._follow = True
        self._updating_scroll = False

        bar = Gtk.Box(spacing=6)
        bar.add_css_class("diff-toolbar")
        self.subtitle = Gtk.Label(xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        self.subtitle.add_css_class("dim-label")
        self.subtitle.add_css_class("caption")

        self.expand_btn = Gtk.ToggleButton(
            icon_name="pan-down-symbolic",
            valign=Gtk.Align.CENTER,
            tooltip_text=tr("Afficher toute la consigne"),
        )
        self.expand_btn.add_css_class("flat")
        self.expand_btn.add_css_class("mini-button")
        self.expand_btn.connect("toggled", self._on_expand_toggled)

        self.compact_btn = Gtk.ToggleButton(
            icon_name="view-conceal-symbolic",
            valign=Gtk.Align.CENTER,
            tooltip_text=tr("Masquer les résultats d'outils (c)"),
        )
        self.compact_btn.add_css_class("flat")
        self.compact_btn.add_css_class("mini-button")
        self.compact_btn.connect("toggled", self._on_compact_toggled)

        self.stop_btn = Gtk.Button(
            icon_name="process-stop-symbolic",
            valign=Gtk.Align.CENTER,
            tooltip_text=tr("Arrêter l'agent (x)"),
        )
        self.stop_btn.add_css_class("flat")
        self.stop_btn.add_css_class("mini-button")
        self.stop_btn.connect("clicked", lambda *_: self._request_stop())

        self.spinner = Gtk.Spinner()
        bar.append(self.subtitle)
        bar.append(self.expand_btn)
        bar.append(self.compact_btn)
        bar.append(self.stop_btn)
        bar.append(self.spinner)

        self.buffer = Gtk.TextBuffer()
        self._install_tags()

        self.view = Gtk.TextView(
            buffer=self.buffer,
            editable=False,
            cursor_visible=False,
            monospace=False,
            wrap_mode=Gtk.WrapMode.WORD_CHAR,
            top_margin=8,
            bottom_margin=24,
            left_margin=12,
            right_margin=14,
        )
        self.view.add_css_class("diff-view")
        self.view.add_css_class("agent-view")

        keys = Gtk.EventControllerKey()
        keys.connect("key-pressed", self._on_key_pressed)
        self.view.add_controller(keys)

        self.scroller = Gtk.ScrolledWindow(hexpand=True, vexpand=True)
        self.scroller.set_child(self.view)
        self._vadj = self.scroller.get_vadjustment()
        self._vadj.connect("value-changed", self._on_scroll_changed)

        self.append(bar)
        self.append(self.scroller)

        self.apply_theme(dark)
        self._refresh_header()
        self._poll_once()
        self._timer_id = GLib.timeout_add(POLL_INTERVAL_MS, self._on_tick)

    def _install_tags(self) -> None:
        md_view.install_markdown_tags(self.buffer)
        table = self.buffer.get_tag_table()
        specs = {
            "agent-prompt-header": {"weight": Pango.Weight.BOLD},
            "agent-thinking": {"style": Pango.Style.ITALIC},
            "agent-tool": {"family": "monospace"},
            "agent-tool-bold": {"family": "monospace", "weight": Pango.Weight.BOLD},
            "agent-result": {"family": "monospace"},
            "agent-error": {"family": "monospace"},
            "agent-plain": {"family": "monospace"},
            "agent-end-ok": {"weight": Pango.Weight.BOLD},
            "agent-end-err": {"weight": Pango.Weight.BOLD},
            "agent-end-warn": {"weight": Pango.Weight.BOLD},
            "agent-task-done": {"family": "monospace"},
            "agent-task-active": {"family": "monospace"},
            "agent-task-todo": {"family": "monospace"},
            "agent-task-text": {"family": "monospace"},
            "agent-mono-dim": {"family": "monospace"},
            "agent-hang": {"left-margin": 16, "indent": -16},
            "agent-indent": {"left-margin": 16},
            "agent-task-hang": {"left-margin": 32, "indent": -32},
        }
        for name, props in specs.items():
            if table.lookup(name) is not None:
                continue
            tag = Gtk.TextTag(name=name)
            for key, value in props.items():
                tag.set_property(key, value)
            table.add(tag)

    def apply_theme(self, dark: bool) -> None:
        """Adapte les couleurs de la vue et du rendu Markdown au thème clair ou sombre."""
        md_view.apply_markdown_theme(self.buffer, dark)
        table = self.buffer.get_tag_table()
        if dark:
            accent = "#62a0ea"
            dim = "#9a9996"
            amber = "#f8e45c"
            green = "#57e389"
            red = "#f66151"
            result_fg = "#9a9996"
        else:
            accent = "#1c71d8"
            dim = "#5e5c64"
            amber = "#986a44"
            green = "#26a269"
            red = "#c01c28"
            result_fg = "#5e5c64"

        updates = {
            "agent-prompt-header": {"foreground": accent},
            "agent-thinking": {"foreground": dim},
            "agent-tool": {"foreground": amber},
            "agent-tool-bold": {"foreground": amber},
            "agent-result": {"foreground": result_fg},
            "agent-error": {"foreground": red},
            "agent-end-ok": {"foreground": green},
            "agent-end-err": {"foreground": red},
            "agent-end-warn": {"foreground": amber},
            "agent-task-done": {"foreground": green},
            "agent-task-active": {"foreground": accent},
            "agent-task-todo": {"foreground": dim},
            "agent-mono-dim": {"foreground": dim},
        }
        for name, props in updates.items():
            tag = table.lookup(name)
            if tag is not None:
                for key, value in props.items():
                    tag.set_property(key, value)

    def focus_view(self) -> bool:
        self.view.grab_focus()
        return False

    def _refresh_header(self) -> None:
        now = int(time.time())
        agent = self.agent
        parts = []
        if agent.tool:
            tool = safe_text(agent.tool)
            parts.append(f"{tool} ({safe_text(agent.agent_type)})" if agent.agent_type else tool)
        model = agent.model or self._tailer.detected_model
        if model:
            parts.append(safe_text(model))
        parts.append(agent_mod.state_label(agent, now))
        parts.append(agent_mod.format_duration(agent.duration_secs(now)))
        if self._compact:
            parts.append(tr("compact"))
        self.subtitle.set_label(" · ".join(parts))
        self.stop_btn.set_visible(agent_mod.is_stoppable(agent))
        if agent.is_active:
            self.spinner.start()
        else:
            self.spinner.stop()

    def update_agent(self, agent) -> None:
        prev_state = self.agent.state
        self.agent = agent
        self._refresh_header()
        if prev_state != agent.state and any(e.kind == "end" for e in self._entries):
            # L'état final peut arriver après la ligne de fin : on la corrige avant de redessiner.
            agent_mod.refresh_end_entry(self._entries, agent, int(time.time()))
            self._rebuild_buffer()
        if not agent.is_active and not self._end_appended:
            self._poll_once()

    def stop(self) -> None:
        self._stopped = True
        if self._timer_id:
            GLib.source_remove(self._timer_id)
            self._timer_id = 0

    def _on_expand_toggled(self, button: Gtk.ToggleButton) -> None:
        expanded = button.get_active()
        self._prompts_expanded = expanded
        button.set_icon_name("pan-up-symbolic" if expanded else "pan-down-symbolic")
        button.set_tooltip_text(tr("Replier la consigne") if expanded else tr("Afficher toute la consigne"))
        self._rebuild_buffer()

    def _on_compact_toggled(self, button: Gtk.ToggleButton) -> None:
        compact = button.get_active()
        self._compact = compact
        button.set_icon_name("view-reveal-symbolic" if compact else "view-conceal-symbolic")
        button.set_tooltip_text(
            tr("Afficher les résultats d'outils (c)") if compact else tr("Masquer les résultats d'outils (c)")
        )
        self._refresh_header()
        self._rebuild_buffer()

    def _request_stop(self) -> None:
        if self._on_stop is not None:
            self._on_stop(self.agent)

    def _on_key_pressed(self, _controller, keyval, _keycode, state) -> bool:
        mods = state & (Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SUPER_MASK)
        if mods:
            return False
        if keyval == Gdk.KEY_e:
            self.expand_btn.set_active(not self.expand_btn.get_active())
            return True
        if keyval == Gdk.KEY_c:
            self.compact_btn.set_active(not self.compact_btn.get_active())
            return True
        if keyval == Gdk.KEY_n:
            self.jump_landmark(forward=True)
            return True
        if keyval == Gdk.KEY_N:
            self.jump_landmark(forward=False)
            return True
        if keyval == Gdk.KEY_x:
            self._request_stop()
            return True
        return False

    def _on_tick(self) -> bool:
        if self.get_root() is not None:
            self._was_rooted = True
        if self._stopped or (self._was_rooted and self.get_root() is None):
            self._timer_id = 0
            return False
        self._refresh_header()
        if self.agent.is_active or not self._tailer.initialized or not self._end_appended:
            self._poll_once()
        return True

    def _poll_once(self) -> None:
        if self._inflight or self._stopped:
            return
        self._inflight = True
        agent_snapshot = self.agent
        eof_flush = not agent_snapshot.is_active
        need_end = (not agent_snapshot.is_active) and (not self._end_appended)
        prev_model = self._tailer.detected_model

        def work():
            reset, entries = self._tailer.read_next(eof_flush=eof_flush)
            end = agent_mod.end_line(agent_snapshot, int(time.time())) if need_end and not self._tailer.has_more else None
            return reset, entries, end, self._tailer.detected_model

        def done(result, error):
            self._inflight = False
            if self._stopped or error is not None or result is None:
                return
            reset, entries, end, detected_model = result
            if detected_model != prev_model:
                self._refresh_header()
            if reset:
                self._entries.clear()
                self._clear_marks()
                self.buffer.set_text("")
                self._end_appended = False
            new_entries = list(entries)
            if end is not None and not self._end_appended:
                new_entries.append(end)
                self._end_appended = True
            if not new_entries:
                return
            self._entries.extend(new_entries)
            removed = agent_mod.prune_entries(self._entries)
            if removed > 0:
                self._rebuild_buffer(removed=removed)
            else:
                for entry in new_entries:
                    self._append_entry(entry)
                if self._follow:
                    GLib.idle_add(self._scroll_to_bottom)

        run_async(work, done)

    def _insert_styled(self, text: str, tags: list[str]) -> None:
        if not text:
            return
        buf = self.buffer
        end = buf.get_end_iter()
        start_off = end.get_offset()
        buf.insert(end, text)
        start_it = buf.get_iter_at_offset(start_off)
        end_it = buf.get_end_iter()
        buf.remove_all_tags(start_it, end_it)
        for tag_name in tags:
            buf.apply_tag_by_name(tag_name, start_it, end_it)

    def _clear_marks(self) -> None:
        for mark in self._entry_marks:
            if mark is not None:
                self.buffer.delete_mark(mark)
        self._entry_marks.clear()
        self._landmark_marks.clear()

    def _top_entry_index(self) -> int | None:
        rect = self.view.get_visible_rect()
        top_it, _ = self.view.get_line_at_y(rect.y)
        top_off = top_it.get_offset()
        best = None
        for idx, mark in enumerate(self._entry_marks):
            if mark is None:
                continue
            off = self.buffer.get_iter_at_mark(mark).get_offset()
            if off <= top_off:
                best = idx
            else:
                break
        return best

    def _rebuild_buffer(self, removed: int = 0) -> None:
        prev_val = self._vadj.get_value()
        was_follow = self._follow
        anchor_idx = None if was_follow else self._top_entry_index()
        if anchor_idx is not None and removed > 0:
            anchor_idx = max(0, anchor_idx - removed)
        self._clear_marks()
        self.buffer.set_text("")
        for entry in self._entries:
            self._append_entry(entry)
        if was_follow:
            GLib.idle_add(self._scroll_to_bottom)
        elif anchor_idx is not None:
            target_mark = None
            for idx in range(anchor_idx, len(self._entry_marks)):
                if self._entry_marks[idx] is not None:
                    target_mark = self._entry_marks[idx]
                    break
            if target_mark is None:
                for idx in range(min(anchor_idx, len(self._entry_marks)) - 1, -1, -1):
                    if self._entry_marks[idx] is not None:
                        target_mark = self._entry_marks[idx]
                        break
            if target_mark is not None:
                GLib.idle_add(self._scroll_to_mark_top, target_mark)
            else:
                GLib.idle_add(self._restore_scroll, prev_val)
        else:
            GLib.idle_add(self._restore_scroll, prev_val)

    def _scroll_to_mark_top(self, mark: Gtk.TextMark) -> bool:
        if self._stopped or mark.get_deleted():
            return False
        self._updating_scroll = True
        self.view.scroll_to_mark(mark, 0.0, True, 0.0, 0.0)
        it = self.buffer.get_iter_at_mark(mark)
        y, _h = self.view.get_line_yrange(it)
        max_val = max(0.0, self._vadj.get_upper() - self._vadj.get_page_size())
        desired = 0.0 if y <= 0 else float(y + self.view.get_top_margin())
        self._vadj.set_value(min(desired, max_val))
        self._updating_scroll = False
        return False

    def jump_landmark(self, forward: bool) -> bool:
        """Fait défiler jusqu'au repère suivant (`forward=True`) ou précédent (`False`)."""
        if not self._landmark_marks:
            return False
        rect = self.view.get_visible_rect()
        # À vadj == 0, `rect.y` vaut `-top_margin` : borner à 0 évite de rester bloqué sur le 1er repère.
        current_y = max(0.0, float(rect.y))
        pairs = []
        for mark in self._landmark_marks:
            if mark.get_deleted():
                continue
            it = self.buffer.get_iter_at_mark(mark)
            y, _h = self.view.get_line_yrange(it)
            pairs.append((float(y), mark))
        if not pairs:
            return False
        target_y = agent_mod.jump_landmark([y for y, _ in pairs], current_y, forward, eps=2.0)
        if target_y is None:
            return False
        ordered = pairs if forward else reversed(pairs)
        target_mark = next((m for y, m in ordered if y == target_y), None)
        if target_mark is None:
            return False
        self._updating_scroll = True
        self.view.scroll_to_mark(target_mark, 0.0, True, 0.0, 0.0)
        max_val = max(0.0, self._vadj.get_upper() - self._vadj.get_page_size())
        desired = 0.0 if target_y <= 0.0 else target_y + float(self.view.get_top_margin())
        self._vadj.set_value(min(desired, max_val))
        if not forward:
            self._follow = False
        else:
            adj = self._vadj
            self._follow = adj.get_value() + adj.get_page_size() >= adj.get_upper() - 24.0
        self._updating_scroll = False
        GLib.idle_add(self._sync_follow_after_jump, forward)
        return True

    def _sync_follow_after_jump(self, forward: bool) -> bool:
        if self._stopped:
            return False
        if not forward:
            self._follow = False
        else:
            adj = self._vadj
            self._follow = adj.get_value() + adj.get_page_size() >= adj.get_upper() - 24.0
        return False

    def _end_tag(self) -> str:
        if self.agent.state == "succeeded":
            return "agent-end-ok"
        if self.agent.state == "failed":
            return "agent-end-err"
        return "agent-end-warn"

    def _append_entry(self, entry: agent_mod.LogEntry) -> None:
        buf = self.buffer
        if self._compact and entry.kind == "result":
            self._entry_marks.append(None)
            return
        if buf.get_char_count() > 0:
            sep = "\n\n" if entry.kind in ("prompt", "thinking", "text", "end") else "\n"
            self._insert_styled(sep, [])
        start_off = buf.get_end_iter().get_offset()

        kind = entry.kind
        if kind == "prompt":
            self._insert_styled(f"▶ {tr('Consigne')}\n", ["agent-prompt-header"])
            src_lines = entry.text.split("\n")
            is_long = len(src_lines) > agent_mod.PROMPT_COLLAPSE_LINES
            if is_long and not self._prompts_expanded:
                md_src = "\n".join(src_lines[: agent_mod.PROMPT_COLLAPSE_LINES])
            else:
                md_src = entry.text
            md_view.render_markdown_to_buffer(buf, md_mod.parse(md_src), append=True, columns=md_view.markdown_columns(self.view))
            if is_long:
                if self._prompts_expanded:
                    hint = tr("e : replier")
                else:
                    extra = len(src_lines) - agent_mod.PROMPT_COLLAPSE_LINES
                    hint = tr_n(
                        "… ({n} ligne de plus · e : tout afficher)",
                        "… ({n} lignes de plus · e : tout afficher)",
                        extra,
                    )
                self._insert_styled("\n", [])
                self._insert_styled(hint, ["dim"])
        elif kind == "thinking":
            if not entry.text:
                self._insert_styled(f"· {tr('réflexion')}", ["agent-thinking"])
            else:
                lines = entry.text.split("\n")
                for idx, raw_line in enumerate(lines):
                    if idx > 0:
                        self._insert_styled("\n", [])
                    if idx == 0:
                        self._insert_styled(f"· {raw_line}" if raw_line else "·", ["agent-thinking", "agent-hang"])
                    else:
                        self._insert_styled(raw_line, ["agent-thinking", "agent-indent"])
        elif kind == "text":
            md_view.render_markdown_to_buffer(buf, md_mod.parse(entry.text), append=True, columns=md_view.markdown_columns(self.view))
        elif kind == "tool":
            lines = entry.text.split("\n")
            first = lines[0] if lines else ""
            if " " in first:
                name, summary = first.split(" ", 1)
            else:
                name, summary = first, ""
            line_start = buf.get_end_iter().get_offset()
            self._insert_styled("⚙ ", ["agent-tool"])
            self._insert_styled(name, ["agent-tool-bold"])
            if summary:
                self._insert_styled(f" {summary}", ["agent-tool"])
            buf.apply_tag_by_name("agent-hang", buf.get_iter_at_offset(line_start), buf.get_end_iter())
            for task_line in lines[1:]:
                self._insert_styled("\n", [])
                t_start = buf.get_end_iter().get_offset()
                if task_line.startswith("✓ "):
                    self._insert_styled("  ", ["agent-task-text"])
                    self._insert_styled("✓ ", ["agent-task-done"])
                    self._insert_styled(task_line[2:], ["agent-task-text"])
                    buf.apply_tag_by_name("agent-task-hang", buf.get_iter_at_offset(t_start), buf.get_end_iter())
                elif task_line.startswith("▸ "):
                    self._insert_styled("  ", ["agent-task-text"])
                    self._insert_styled("▸ ", ["agent-task-active"])
                    self._insert_styled(task_line[2:], ["agent-task-text"])
                    buf.apply_tag_by_name("agent-task-hang", buf.get_iter_at_offset(t_start), buf.get_end_iter())
                elif task_line.startswith("○ "):
                    self._insert_styled("  ", ["agent-task-text"])
                    self._insert_styled("○ ", ["agent-task-todo"])
                    self._insert_styled(task_line[2:], ["agent-task-text"])
                    buf.apply_tag_by_name("agent-task-hang", buf.get_iter_at_offset(t_start), buf.get_end_iter())
                else:
                    self._insert_styled(f"  {task_line}", ["agent-mono-dim", "agent-hang"])
        elif kind in ("result", "error"):
            tag = "agent-error" if kind == "error" else "agent-result"
            lines = entry.text.split("\n")
            for idx, raw_line in enumerate(lines):
                if idx > 0:
                    self._insert_styled("\n", [])
                prefix = "↳ " if idx == 0 else "  "
                self._insert_styled(f"{prefix}{raw_line}", [tag, "agent-hang"])
        elif kind == "plain":
            self._insert_styled(entry.text, ["agent-plain"])
        elif kind == "end":
            self._insert_styled(entry.text, [self._end_tag()])

        mark = buf.create_mark(None, buf.get_iter_at_offset(start_off), False)
        self._entry_marks.append(mark)
        if agent_mod.is_landmark_kind(kind):
            self._landmark_marks.append(mark)

    def _scroll_to_bottom(self) -> bool:
        if self._stopped or not self._follow:
            return False
        self._updating_scroll = True
        upper = self._vadj.get_upper()
        page = self._vadj.get_page_size()
        self._vadj.set_value(max(0.0, upper - page))
        self._updating_scroll = False
        return False

    def _restore_scroll(self, value: float) -> bool:
        if self._stopped:
            return False
        self._updating_scroll = True
        max_val = max(0.0, self._vadj.get_upper() - self._vadj.get_page_size())
        self._vadj.set_value(min(max(0.0, value), max_val))
        self._updating_scroll = False
        return False

    def _on_scroll_changed(self, adj) -> None:
        if self._updating_scroll:
            return
        at_bottom = adj.get_value() + adj.get_page_size() >= adj.get_upper() - 24.0
        self._follow = at_bottom
