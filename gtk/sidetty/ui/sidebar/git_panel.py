"""Panneau « contrôle de source » : branche, synchro, message de commit, modifications."""

import os
import shlex
import shutil
import signal
import subprocess

from gi.repository import Adw, Gdk, Gio, Gtk, Pango

from ...config import safe_int
from .files_panel import FilesTreeView, MarkdownListView
from ...git import GitError, display_ref
from .graph_view import GraphView
from ...i18n import N_, commit_prompt, tr, tr_n
from ..logo import LogoArea
from ...util import clear_box, relative_time, run_async, safe_text, shorten_home

MAX_ROWS_PER_SECTION = 800
OPERATION_LABELS = {
    "merge": N_("Fusion en cours : résous les conflits, indexe-les puis fais le commit."),
    "rebase": N_("Rebase en cours."),
    "cherry-pick": N_("Cherry-pick en cours."),
    "revert": N_("Revert en cours."),
}


def _mini_button(icon, tooltip, callback):
    button = Gtk.Button(icon_name=icon, tooltip_text=tooltip, valign=Gtk.Align.CENTER)
    button.add_css_class("flat")
    button.add_css_class("mini-button")
    button.connect("clicked", lambda *_: callback())
    return button


class ChangeRow(Gtk.ListBoxRow):
    __gtype_name__ = "SidettyChangeRow"

    def __init__(self, change, panel):
        super().__init__()
        self.change = change
        self.add_css_class("change-row")
        box = Gtk.Box(spacing=6, margin_start=8, margin_end=4)

        path = safe_text(change.path)
        directory, name = os.path.split(path)
        name_label = Gtk.Label(label=name, xalign=0, ellipsize=Pango.EllipsizeMode.END)
        if change.code == "D":
            name_label.add_css_class("deleted-file")
        dir_label = Gtk.Label(label=directory, xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.START)
        dir_label.add_css_class("dim-label")
        dir_label.add_css_class("caption")

        actions = Gtk.Box()
        actions.add_css_class("row-actions")
        if change.group == "staged":
            actions.append(_mini_button("list-remove-symbolic", tr("Retirer de l'index"), lambda: panel.unstage([change])))
        else:
            if change.group in ("unstaged", "untracked"):
                actions.append(_mini_button("edit-undo-symbolic", tr("Annuler les modifications"), lambda: panel.discard([change])))
            tip = tr("Marquer comme résolu (indexer)") if change.group == "conflict" else tr("Indexer")
            actions.append(_mini_button("list-add-symbolic", tip, lambda: panel.stage([change])))

        code = Gtk.Label(label=change.code, width_chars=1)
        code.add_css_class("status-code")
        code.add_css_class("status-conflict" if change.group == "conflict" else f"status-{change.code}")

        for widget in (name_label, dir_label, actions, code):
            box.append(widget)
        self.set_child(box)
        tooltip = f"{path} — {change.label}"
        if change.orig_path:
            tooltip = f"{safe_text(change.orig_path)} → {path} — {change.label}"
        self.set_tooltip_text(tooltip)


class ChangeSection(Gtk.Box):
    __gtype_name__ = "SidettyChangeSection"

    def __init__(self, panel, key, title, changes, buttons):
        super().__init__(orientation=Gtk.Orientation.VERTICAL)
        self.panel = panel
        self.key = key
        expanded = not panel.collapsed.get(key, False)

        header = Gtk.Box(spacing=2)
        header.add_css_class("sub-header")
        self.arrow = Gtk.Button(icon_name="pan-down-symbolic" if expanded else "pan-end-symbolic")
        self.arrow.add_css_class("flat")
        self.arrow.add_css_class("mini-button")
        self.arrow.connect("clicked", lambda *_: self.toggle())
        label = Gtk.Label(label=title, xalign=0, hexpand=True)
        label.add_css_class("sub-title")
        click = Gtk.GestureClick()
        click.connect("released", lambda *_: self.toggle())
        label.add_controller(click)
        header.append(self.arrow)
        header.append(label)
        for button in buttons:
            header.append(button)
        count = Gtk.Label(label=str(len(changes)), valign=Gtk.Align.CENTER, margin_end=6)
        count.add_css_class("count-badge")
        header.append(count)

        self.list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE, visible=expanded)
        self.list.set_activate_on_single_click(True)
        self.list.add_css_class("change-list")
        self.list.connect("row-activated", lambda _l, row: isinstance(row, ChangeRow) and panel.open_diff(row.change))
        for change in changes[:MAX_ROWS_PER_SECTION]:
            self.list.append(ChangeRow(change, panel))
        if len(changes) > MAX_ROWS_PER_SECTION:
            more = Gtk.Label(label=tr("… et {n} autres fichiers", n=len(changes) - MAX_ROWS_PER_SECTION), xalign=0, margin_start=12)
            more.add_css_class("dim-label")
            row = Gtk.ListBoxRow(activatable=False, selectable=False)
            row.set_child(more)
            self.list.append(row)

        self.append(header)
        self.append(self.list)

    def toggle(self):
        expanded = not self.list.get_visible()
        self.list.set_visible(expanded)
        self.arrow.set_icon_name("pan-down-symbolic" if expanded else "pan-end-symbolic")
        self.panel.collapsed[self.key] = not expanded


class BranchRow(Gtk.ListBoxRow):
    __gtype_name__ = "SidettyBranchRow"

    def __init__(self, branch, popover):
        super().__init__()
        self.branch = branch
        self.add_css_class("change-row")
        box = Gtk.Box(spacing=6, margin_start=4, margin_end=2, margin_top=2, margin_bottom=2)
        check = Gtk.Image(icon_name="object-select-symbolic")
        check.set_opacity(1 if branch.current else 0)
        texts = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, hexpand=True)
        name = Gtk.Label(label=display_ref(branch.name), xalign=0, ellipsize=Pango.EllipsizeMode.MIDDLE)
        if branch.current:
            name.add_css_class("heading")
        details = [relative_time(branch.date)] if branch.date else []
        if branch.subject:
            details.append(safe_text(branch.subject))
        sub = Gtk.Label(label=" · ".join(details), xalign=0, ellipsize=Pango.EllipsizeMode.END)
        sub.add_css_class("dim-label")
        sub.add_css_class("caption")
        texts.append(name)
        texts.append(sub)
        box.append(check)
        box.append(texts)
        if not branch.current and branch.worktree_path:
            wt_name = os.path.basename(branch.worktree_path.rstrip(os.sep)) or branch.worktree_path
            wt_chip = Gtk.Label(
                label=f"⎇ {safe_text(wt_name)}",
                valign=Gtk.Align.CENTER,
                tooltip_text=shorten_home(branch.worktree_path),
            )
            wt_chip.add_css_class("count-badge")
            box.append(wt_chip)
        if not branch.remote and not branch.current and branch.merged:
            chip = Gtk.Label(label=tr("fusionnée"), valign=Gtk.Align.CENTER)
            chip.add_css_class("merged-chip")
            box.append(chip)
        if not branch.current:
            actions = Gtk.Box()
            actions.add_css_class("row-actions")
            if not branch.worktree_path:
                actions.append(_mini_button("folder-new-symbolic", tr("Nouveau worktree"), lambda: popover.new_worktree(branch)))
            actions.append(_mini_button("sidetty-merge-symbolic", tr("Fusionner dans la branche courante"), lambda: popover.merge(branch)))
            if not branch.remote:
                actions.append(_mini_button("user-trash-symbolic", tr("Supprimer la branche"), lambda: popover.delete(branch)))
            box.append(actions)
        self.set_child(box)
        self.set_tooltip_text(display_ref(branch.name) + (f" → {display_ref(branch.upstream)}" if branch.upstream else ""))


class BranchPopover(Gtk.Popover):
    __gtype_name__ = "SidettyBranchPopover"

    def __init__(self, panel):
        super().__init__()
        self.panel = panel
        self.branches = []
        self._load_token = None
        self.add_css_class("menu")
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6, margin_top=6, margin_bottom=6, margin_start=6, margin_end=6)
        box.set_size_request(340, -1)
        self.search = Gtk.SearchEntry(placeholder_text=tr("Filtrer, ou nom d'une nouvelle branche"))
        self.search.connect("search-changed", self._on_search_changed)
        self.search.connect("activate", self._on_search_activate)
        self.create_button = Gtk.Button(visible=False)
        self.create_button.add_css_class("flat")
        self.create_button.connect("clicked", lambda *_: self._create(self.search.get_text().strip()))

        self.list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.list.set_activate_on_single_click(True)
        self.list.add_css_class("change-list")
        self.list.set_filter_func(self._filter)
        self.list.set_header_func(self._header)
        self.list.connect("row-activated", lambda _l, row: self._switch(row.branch))
        scroller = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, propagate_natural_height=True, max_content_height=380)
        scroller.set_child(self.list)
        box.append(self.search)
        box.append(self.create_button)
        box.append(scroller)
        self.set_child(box)
        self.connect("show", self._on_show)
        key_ctl = Gtk.EventControllerKey()
        key_ctl.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        key_ctl.connect("key-pressed", self._on_key_pressed)
        self.add_controller(key_ctl)

    def _on_key_pressed(self, _controller, keyval, _keycode, state):
        ctrl = bool(state & Gdk.ModifierType.CONTROL_MASK)
        alt = bool(state & Gdk.ModifierType.ALT_MASK)
        if ctrl and not alt and keyval in (Gdk.KEY_w, Gdk.KEY_W):
            branch_name = None
            widget = self.panel.window.get_focus()
            while widget is not None and widget is not self:
                if isinstance(widget, BranchRow):
                    branch_name = widget.branch.name
                    break
                widget = widget.get_parent()
            if branch_name is None:
                text = self.search.get_text().strip()
                exact = next((b.name for b in self.branches if b.name == text), None)
                if exact is not None:
                    branch_name = exact
                else:
                    row = self.list.get_first_child()
                    while row is not None:
                        if isinstance(row, BranchRow) and row.get_child_visible():
                            branch_name = row.branch.name
                            break
                        row = row.get_next_sibling()
                    if branch_name is None and text:
                        branch_name = text
            self.popdown()
            self.panel.window.show_new_worktree(initial_branch=branch_name, initial_branches=list(self.branches))
            return True
        return False

    def clear(self):
        self._load_token = None
        self.branches = []
        clear_box(self.list)
        self.create_button.set_visible(False)

    def _on_show(self, *_args):
        self.search.set_text("")
        self.search.grab_focus()
        self.clear()
        project = self.panel.project
        if project is None or not project.repo.is_repo:
            return
        repo = project.repo
        token = object()
        self._load_token = token

        def done(branches, error):
            if self._load_token is not token or self.panel.project is not project:
                return
            if error is not None:
                self.panel.window.show_error(tr("Branches"), str(error))
                return
            self.branches = branches
            clear_box(self.list)
            ordered = sorted(branches, key=lambda b: (b.remote, not b.current))
            for branch in ordered:
                self.list.append(BranchRow(branch, self))
            self._on_search_changed()

        run_async(repo.branches, done)

    def _filter(self, row):
        text = self.search.get_text().strip().lower()
        return not text or text in row.branch.name.lower()

    def _header(self, row, before):
        if before is None or before.branch.remote != row.branch.remote:
            label = Gtk.Label(label=tr("Distantes") if row.branch.remote else tr("Locales"), xalign=0, margin_start=8, margin_top=6)
            label.add_css_class("sub-title")
            row.set_header(label)
        else:
            row.set_header(None)

    def _on_search_changed(self, *_args):
        self.list.invalidate_filter()
        text = self.search.get_text().strip()
        exists = any(b.name == text for b in self.branches)
        self.create_button.set_visible(bool(text) and not exists)
        self.create_button.set_label(tr("Créer la branche « {name} »", name=text))

    def _on_search_activate(self, *_args):
        text = self.search.get_text().strip()
        if not text:
            return
        match = next((b for b in self.branches if b.name == text), None)
        if match:
            self._switch(match)
        else:
            self._create(text)

    def _switch(self, branch):
        self.popdown()
        if branch.current:
            return
        if branch.worktree_path:
            self.panel.window.open_or_activate_worktree(branch.worktree_path)
            return
        project = self.panel.project
        if project is None:
            return
        # Même protection que la liste des projets : si un programme travaille dans ce dossier,
        # sidetty demande d'abord et propose un worktree.
        self.panel.window.switch_project_branch(project, branch.name, remote=branch.remote)

    def new_worktree(self, branch):
        self.popdown()
        self.panel.window.show_new_worktree(initial_branch=branch.name, initial_branches=list(self.branches))

    def _create(self, name):
        if not name:
            return
        self.popdown()
        project = self.panel.project
        if project is None:
            return
        # `git switch -c` change la branche du dossier : même protection qu'une bascule.
        self.panel.window.switch_project_branch(project, name, create=True)

    def merge(self, branch):
        self.popdown()
        panel = self.panel
        project = panel.project
        if project is None:
            return
        # Noms masqués (caractères de contrôle et bidi) : la fenêtre montre le nom vu dans la liste.
        current = display_ref(project.status.branch) if project.status and project.status.branch else "HEAD"
        shown = display_ref(branch.name)
        repo = project.repo
        panel.window.confirm(
            tr("Fusionner la branche ?"),
            tr("Fusionner « {branch} » dans « {current} ».", branch=shown, current=current),
            tr("Fusionner"),
            lambda: panel.run_git(
                tr("Fusion de {name}", name=shown),
                lambda: repo.merge(branch.name, remote=branch.remote),
                success=tr("« {branch} » fusionnée dans « {current} »", branch=shown, current=current),
                project=project,
            ),
            destructive=False,
        )

    def delete(self, branch):
        self.popdown()
        panel = self.panel
        project = panel.project
        if project is None:
            return
        repo = project.repo
        shown = display_ref(branch.name)
        body = (
            tr("La branche locale « {name} » sera supprimée.", name=shown)
            if branch.merged
            else tr("La branche locale « {name} » sera supprimée (git refusera si elle n'est pas fusionnée).", name=shown)
        )
        panel.window.confirm(
            tr("Supprimer la branche ?"),
            body,
            tr("Supprimer"),
            lambda: panel.run_git(
                tr("Suppression de {name}", name=shown),
                lambda: repo.delete_branch(branch.name),
                success=tr("Branche « {name} » supprimée", name=shown),
                project=project,
            ),
        )


class GitPanel(Gtk.Box):
    __gtype_name__ = "SidettyGitPanel"

    def __init__(self, window):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, vexpand=True)
        self.window = window
        self.project = None
        self.collapsed = {}
        self._changes_sig = None
        self._busy = 0
        self._network_busy = 0
        self._ai_busy = False
        self._active_tab = "changes"
        self._updating_tabs = False
        self._git_collapsed = False
        self._graph_collapsed = False
        self._layout_mode = None
        self._graph_split = safe_int(self.window.state.get("graph_split", 230), 230, min_value=60, max_value=16384)

        self._install_actions()

        self.root_stack = Gtk.Stack(vexpand=True)
        self.root_stack.add_named(self._build_placeholder(), "none")
        self.root_stack.add_named(self._build_active(), "active")
        self.append(self.root_stack)

    # -- construction ------------------------------------------------------ #

    def _install_actions(self):
        group = Gio.SimpleActionGroup()
        for name, callback, needs_repo in (
            ("commit", lambda: self.commit(), True),
            ("commit-push", lambda: self.commit(push=True), True),
            ("commit-amend", lambda: self.commit(amend=True), True),
            ("fetch", lambda: self.network(N_("Fetch"), "fetch"), True),
            ("pull", lambda: self.network(N_("Pull"), "pull"), True),
            ("push", lambda: self.network(N_("Push"), "push"), True),
            ("sync", lambda: self.network(N_("Synchronisation"), "sync"), True),
            ("stash", lambda: self.run_git(tr("Remise"), self.project.repo.stash, success=tr("Modifications remisées (stash)")), True),
            ("stash-pop", lambda: self.run_git(tr("Application de la remise"), self.project.repo.stash_pop, success=tr("Remise appliquée")), True),
            ("refresh", self._refresh_all, False),
            ("stage-all", lambda: self.stage_all(), True),
            ("unstage-all", lambda: self.unstage_all(), True),
        ):
            action = Gio.SimpleAction.new(name, None)

            def on_activate(_a, _p, cb=callback, req=needs_repo):
                if self.project is None:
                    return
                if req and not self.project.repo.is_repo:
                    return
                cb()

            action.connect("activate", on_activate)
            group.add_action(action)
        self.actions = group
        self.insert_action_group("git", group)

    def _refresh_all(self):
        self.window.git_ctl.request(self.project, 0)
        self.graph.reload(force=True)
        self.refresh_active_tab()

    def _build_placeholder(self):
        label = Gtk.Label(label=tr("Aucun projet ouvert"), vexpand=True)
        label.add_css_class("dim-label")
        return label

    def _build_loading(self):
        label = Gtk.Label(label=tr("Lecture du dépôt…"), vexpand=True)
        label.add_css_class("dim-label")
        return label

    def _build_norepo(self):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10, valign=Gtk.Align.START, margin_top=24, margin_start=16, margin_end=16)
        title = Gtk.Label(label=tr("Pas de dépôt git"), xalign=0)
        title.add_css_class("heading")
        body = Gtk.Label(label=tr("Ce dossier n'est pas versionné avec git."), xalign=0, wrap=True)
        body.add_css_class("dim-label")
        button = Gtk.Button(label=tr("Initialiser un dépôt"), halign=Gtk.Align.START)
        button.add_css_class("suggested-action")
        button.connect("clicked", lambda *_: self._init_repo())
        for widget in (title, body, button):
            box.append(widget)
        return box

    def _build_active(self):
        self._active_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, vexpand=True)
        self._git_card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, vexpand=True)

        header = Gtk.Box(spacing=2)
        header.add_css_class("section-header")
        self.toggle_btn = Gtk.Button(hexpand=True)
        self.toggle_btn.add_css_class("flat")
        self.toggle_btn.add_css_class("card-header-toggle")
        toggle_box = Gtk.Box(spacing=4)
        self.chevron = Gtk.Label(label="▾")
        self.chevron.add_css_class("card-chevron")
        self.title_label = Gtk.Label(label=tr("CONTRÔLE DE SOURCE"), xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        self.title_label.add_css_class("section-title")
        self.collapsed_count = Gtk.Label(valign=Gtk.Align.CENTER, visible=False)
        self.collapsed_count.add_css_class("count-badge")
        toggle_box.append(self.chevron)
        toggle_box.append(self.title_label)
        toggle_box.append(self.collapsed_count)
        self.toggle_btn.set_child(toggle_box)
        self.toggle_btn.connect("clicked", lambda *_: self.window.toggle_card("git"))

        self.spinner = Gtk.Spinner()
        refresh = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Actualiser (Ctrl+Maj+R)"), action_name="git.refresh")
        refresh.add_css_class("flat")
        refresh.add_css_class("mini-button")
        menu = Gio.Menu()
        net = Gio.Menu()
        net.append(tr("Fetch"), "git.fetch")
        net.append(tr("Pull"), "git.pull")
        net.append(tr("Push"), "git.push")
        menu.append_section(None, net)
        index = Gio.Menu()
        index.append(tr("Tout indexer"), "git.stage-all")
        index.append(tr("Tout retirer de l'index"), "git.unstage-all")
        menu.append_section(None, index)
        stash = Gio.Menu()
        stash.append(tr("Remiser les modifications (stash)"), "git.stash")
        stash.append(tr("Appliquer la dernière remise (stash pop)"), "git.stash-pop")
        menu.append_section(None, stash)
        more = Gtk.MenuButton(icon_name="view-more-symbolic", menu_model=menu, tooltip_text=tr("Plus d'actions git"))
        more.add_css_class("flat")
        more.add_css_class("mini-button")
        for widget in (self.toggle_btn, self.spinner, refresh, more):
            header.append(widget)
        self._git_card.append(header)

        # Rangée d'onglets : Modifications · Fichiers · Markdown (largeurs égales, toujours visible).
        self._git_body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, vexpand=True)
        tab_bar = Gtk.Box(homogeneous=True)
        tab_bar.add_css_class("linked")
        tab_bar.add_css_class("git-tabs")
        self.tab_buttons = {}
        first_btn = None
        for key, label in (
            ("changes", tr("Modifications")),
            ("files", tr("Fichiers")),
            ("markdown", "Markdown"),
        ):
            btn = Gtk.ToggleButton(label=label)
            if first_btn is None:
                first_btn = btn
                btn.set_active(True)
            else:
                btn.set_group(first_btn)
            btn.connect("toggled", self._on_tab_toggled, key)
            tab_bar.append(btn)
            self.tab_buttons[key] = btn
        self._git_body.append(tab_bar)

        # Contenu de l'onglet Modifications (lecture / pas de dépôt / dépôt).
        self.stack = Gtk.Stack(vexpand=True)
        self.stack.add_named(self._build_loading(), "loading")
        self.stack.add_named(self._build_norepo(), "norepo")
        self.stack.add_named(self._build_repo(), "repo")

        self.files_view = FilesTreeView(self.window)
        self.md_view = MarkdownListView(self.window)

        self.tab_stack = Gtk.Stack(vexpand=True)
        self.tab_stack.add_named(self.stack, "changes")
        self.tab_stack.add_named(self.files_view, "files")
        self.tab_stack.add_named(self.md_view, "markdown")
        self._git_body.append(self.tab_stack)
        self._git_card.append(self._git_body)

        # Carte Git | graphe des commits en bas (panneau redimensionnable si les deux sont dépliés).
        self.graph = GraphView(self.window)
        self.vpaned = Gtk.Paned(orientation=Gtk.Orientation.VERTICAL, vexpand=True)
        self._flat_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, visible=False)
        self._flat_sep = Gtk.Separator()
        self._active_box.append(self.vpaned)
        self._active_box.append(self._flat_box)
        self._sync_git_graph_layout()
        return self._active_box

    # -- repli des cartes Git et Graphe ------------------------------------ #

    def set_cards_collapsed(self, git_collapsed, graph_collapsed):
        self._git_collapsed = bool(git_collapsed)
        self._graph_collapsed = bool(graph_collapsed)
        self._sync_git_graph_layout()
        self._refresh_header()

    def graph_split_position(self):
        if self._layout_mode == "paned":
            pos = self.vpaned.get_position()
            if pos > 0:
                self._graph_split = pos
        return self._graph_split

    def _sync_git_graph_layout(self):
        want_paned = not self._git_collapsed and not self._graph_collapsed
        mode = "paned" if want_paned else "flat"
        if mode != self._layout_mode:
            if self._layout_mode == "paned":
                pos = self.vpaned.get_position()
                if pos > 0:
                    self._graph_split = pos
                self.vpaned.set_start_child(None)
                self.vpaned.set_end_child(None)
                self.vpaned.set_visible(False)
            elif self._layout_mode == "flat":
                for child in (self._git_card, self._flat_sep, self.graph):
                    if child.get_parent() is self._flat_box:
                        self._flat_box.remove(child)
                self._flat_box.set_visible(False)

            self._layout_mode = mode
            if mode == "paned":
                self.vpaned.set_start_child(self._git_card)
                self.vpaned.set_end_child(self.graph)
                self.vpaned.set_shrink_start_child(False)
                self.vpaned.set_shrink_end_child(False)
                self.vpaned.set_position(self._graph_split)
                self.vpaned.set_visible(True)
            else:
                self._flat_box.append(self._git_card)
                self._flat_box.append(self._flat_sep)
                self._flat_box.append(self.graph)
                self._flat_box.set_visible(True)

        self._git_body.set_visible(not self._git_collapsed)
        self.graph.set_collapsed(self._graph_collapsed)
        both_collapsed = self._git_collapsed and self._graph_collapsed
        self._git_card.set_vexpand(not self._git_collapsed)
        self.graph.set_vexpand(not self._graph_collapsed)
        self._flat_box.set_vexpand(not both_collapsed)
        self._active_box.set_vexpand(not both_collapsed)
        self._sync_root_expand()

    def _sync_root_expand(self):
        both_collapsed = self._git_collapsed and self._graph_collapsed
        expand = self.project is None or not both_collapsed
        self.root_stack.set_vexpand(expand)
        self.set_vexpand(expand)

    def _refresh_header(self):
        self.chevron.set_label("▸" if self._git_collapsed else "▾")
        if not self._git_collapsed:
            self.title_label.set_label(tr("CONTRÔLE DE SOURCE"))
            self.collapsed_count.set_visible(False)
            return
        project = self.project
        st = project.status if project else None
        if project is not None and project.repo.is_repo and st is not None:
            branch = tr("détachée") if st.detached else display_ref(st.branch)
            self.title_label.set_label(f"Git · {branch}")
            total = st.total
            self.collapsed_count.set_visible(total > 0)
            if total > 0:
                self.collapsed_count.set_label(str(total))
        else:
            self.title_label.set_label("Git")
            self.collapsed_count.set_visible(False)

    def _build_repo(self):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, vexpand=True)

        # Branche + synchronisation
        bar = Gtk.Box(spacing=6, margin_start=8, margin_end=8, margin_bottom=6)
        self.branch_label = Gtk.Label(xalign=0, ellipsize=Pango.EllipsizeMode.MIDDLE, hexpand=True)
        branch_content = Gtk.Box(spacing=6)
        branch_content.append(Gtk.Image(icon_name="sidetty-branch-symbolic"))
        branch_content.append(self.branch_label)
        branch_content.append(Gtk.Image(icon_name="pan-down-symbolic"))
        self.branch_button = Gtk.MenuButton(hexpand=True, tooltip_text=tr("Changer de branche"))
        self.branch_button.set_child(branch_content)
        self.branch_popover = BranchPopover(self)
        self.branch_button.set_popover(self.branch_popover)
        self.sync_button = Gtk.Button(tooltip_text=tr("Synchroniser : pull puis push"))
        self.sync_content = Adw.ButtonContent(icon_name="view-refresh-symbolic", label="")
        self.sync_button.set_child(self.sync_content)
        self.sync_button.set_action_name("git.sync")
        bar.append(self.branch_button)
        bar.append(self.sync_button)
        box.append(bar)

        # Opération en cours (fusion, rebase…)
        self.op_bar = Gtk.Box(spacing=6, visible=False)
        self.op_bar.add_css_class("op-banner")
        self.op_label = Gtk.Label(xalign=0, hexpand=True, wrap=True)
        self.op_label.add_css_class("caption")
        self.op_continue = Gtk.Button(label=tr("Continuer"), valign=Gtk.Align.CENTER)
        self.op_continue.connect("clicked", lambda *_: self._continue_operation())
        self.op_abort = Gtk.Button(label=tr("Abandonner"), valign=Gtk.Align.CENTER)
        self.op_abort.add_css_class("destructive-action")
        self.op_abort.connect("clicked", lambda *_: self._abort_operation())
        for widget in (self.op_label, self.op_continue, self.op_abort):
            self.op_bar.append(widget)
        box.append(self.op_bar)

        # Message de commit
        commit_area = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6, margin_start=8, margin_end=8, margin_bottom=8)
        overlay = Gtk.Overlay()
        self.message = Gtk.TextView(
            wrap_mode=Gtk.WrapMode.WORD_CHAR, accepts_tab=False, top_margin=7, bottom_margin=7, left_margin=8, right_margin=32
        )
        self.message.add_css_class("commit-message")
        self.message.get_buffer().connect("changed", lambda *_: self._update_placeholder())
        keys = Gtk.EventControllerKey()
        keys.connect("key-pressed", self._on_message_key)
        self.message.add_controller(keys)
        scroller = Gtk.ScrolledWindow(
            hscrollbar_policy=Gtk.PolicyType.NEVER, propagate_natural_height=True, min_content_height=36, max_content_height=150
        )
        scroller.add_css_class("commit-box")
        scroller.set_child(self.message)
        overlay.set_child(scroller)
        self.placeholder = Gtk.Label(xalign=0, yalign=0, margin_start=9, margin_top=8, margin_end=34, ellipsize=Pango.EllipsizeMode.END)
        self.placeholder.set_can_target(False)
        self.placeholder.add_css_class("dim-label")
        overlay.add_overlay(self.placeholder)
        self._has_ai = bool(self.window.settings.get("commit_message_command")) or shutil.which("claude") is not None
        self.ai_button = Gtk.Button(
            icon_name="sidetty-sparkle-symbolic", halign=Gtk.Align.END, valign=Gtk.Align.START, margin_top=4, margin_end=4,
            tooltip_text=tr("Générer le message de commit avec Claude"), visible=self._has_ai,
        )
        self.ai_button.add_css_class("flat")
        self.ai_button.add_css_class("mini-button")
        self.ai_button.connect("clicked", lambda *_: self.generate_message())
        overlay.add_overlay(self.ai_button)
        commit_area.append(overlay)

        commit_menu = Gio.Menu()
        commit_menu.append(tr("Commit et push"), "git.commit-push")
        commit_menu.append(tr("Modifier le dernier commit (amend)"), "git.commit-amend")
        self.commit_button = Adw.SplitButton(menu_model=commit_menu, dropdown_tooltip=tr("Autres façons de faire le commit"))
        self.commit_content = Adw.ButtonContent(icon_name="object-select-symbolic", label=tr("Commit"))
        self.commit_button.set_child(self.commit_content)
        self.commit_button.add_css_class("suggested-action")
        self.commit_button.connect("clicked", lambda *_: self.commit())
        commit_area.append(self.commit_button)
        box.append(commit_area)

        # Liste des modifications
        self.changes_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, margin_bottom=8)
        changes_keys = Gtk.EventControllerKey()
        changes_keys.connect("key-pressed", self._on_changes_key)
        self.changes_box.add_controller(changes_keys)
        changes_scroller = Gtk.ScrolledWindow(vexpand=True, hscrollbar_policy=Gtk.PolicyType.NEVER)
        changes_scroller.set_child(self.changes_box)
        box.append(Gtk.Separator())
        box.append(changes_scroller)
        return box

    # -- onglets ----------------------------------------------------------- #

    def _on_tab_toggled(self, button, key):
        if self._updating_tabs or not button.get_active():
            return
        self._apply_tab(key)

    def _apply_tab(self, key):
        self._active_tab = key
        self.tab_stack.set_visible_child_name(key)
        self.files_view.set_tab_visible(key == "files")
        self.md_view.set_tab_visible(key == "markdown")

    def set_tab(self, key, focus=False):
        btn = self.tab_buttons.get(key)
        if btn is not None and not btn.get_active():
            self._updating_tabs = True
            btn.set_active(True)
            self._updating_tabs = False
        self._apply_tab(key)
        if focus:
            if key == "changes":
                self.focus_changes()
            elif key == "files":
                self.files_view.focus_view()
            elif key == "markdown":
                self.md_view.focus_view()

    def refresh_active_tab(self):
        if self._active_tab == "files":
            self.files_view.refresh()
        elif self._active_tab == "markdown":
            self.md_view.refresh()

    # -- liaison au projet ------------------------------------------------- #

    def set_project(self, project):
        if self.project is not None:
            self.project.draft = self._message_text()
        self.branch_popover.popdown()
        self.branch_popover.clear()
        self.project = project
        self._changes_sig = None
        self.message.get_buffer().set_text(project.draft if project else "")
        if project is None:
            self.root_stack.set_visible_child_name("none")
            self.files_view.set_project(None)
            self.md_view.set_project(None)
            self.graph.set_project(None)
            self._sync_root_expand()
            self._refresh_header()
            return
        self.root_stack.set_visible_child_name("active")
        self.files_view.set_project(project)
        self.md_view.set_project(project)
        self.graph.set_project(project)
        self._sync_root_expand()
        self.update_status()

    def update_status(self):
        project = self.project
        if project is None:
            return
        if not project.repo.discovered:
            self.stack.set_visible_child_name("loading")
            self._refresh_header()
            return
        if not project.repo.is_repo:
            self.stack.set_visible_child_name("norepo")
            self._refresh_header()
            return
        if self.stack.get_visible_child_name() != "repo":
            self.stack.set_visible_child_name("repo")
            if self.graph.project is not project:
                self.graph.set_project(project)
        st = project.status
        if st is None:
            self._refresh_header()
            return

        if st.detached:
            self.branch_label.set_label(tr("HEAD détachée ({sha})", sha=st.oid[:7] if st.oid else "?"))
        else:
            self.branch_label.set_label(display_ref(st.branch))

        if not st.remotes or st.detached:
            self.sync_button.set_visible(False)
        elif not st.upstream:
            self.sync_button.set_visible(True)
            self.sync_content.set_icon_name("send-to-symbolic")
            self.sync_content.set_label(tr("Publier"))
            remote = "origin" if "origin" in st.remotes else st.remotes[0]
            self.sync_button.set_tooltip_text(tr("Publier la branche sur {remote}", remote=remote))
        else:
            self.sync_button.set_visible(True)
            self.sync_content.set_icon_name("view-refresh-symbolic")
            self.sync_content.set_label(f"{st.behind}↓ {st.ahead}↑" if (st.ahead or st.behind) else "")
            self.sync_button.set_tooltip_text(tr("Synchroniser avec {upstream} : pull puis push", upstream=st.upstream))

        op = st.operation
        self.op_bar.set_visible(op is not None)
        if op:
            op_label = OPERATION_LABELS.get(op)
            self.op_label.set_label(tr(op_label) if op_label is not None else op)
            self.op_continue.set_visible(op != "merge")

        self._update_placeholder()
        if st.staged:
            self.commit_content.set_label(tr("Commit"))
            self.commit_button.set_tooltip_text(tr("Commit des modifications indexées (Ctrl+Entrée)"))
        elif st.unstaged or st.untracked:
            self.commit_content.set_label(tr("Commit (tout)"))
            self.commit_button.set_tooltip_text(tr("Rien n'est indexé : toutes les modifications seront incluses (Ctrl+Entrée)"))
        else:
            self.commit_content.set_label(tr("Commit"))
            self.commit_button.set_tooltip_text(tr("Aucune modification"))
        self.commit_button.set_sensitive(self._busy == 0)

        self.ai_button.set_visible(self._has_ai)

        sig = st.changes_signature()
        if sig != self._changes_sig:
            self._changes_sig = sig
            self._rebuild_changes(st)
        self.files_view.update_git_status()
        self.graph.reload()
        self._refresh_header()

    def _rebuild_changes(self, st):
        box = self.changes_box
        clear_box(box)
        if st.conflicts:
            box.append(ChangeSection(self, "conflicts", tr("Conflits de fusion"), st.conflicts, [
                _mini_button("list-add-symbolic", tr("Tout marquer comme résolu"), lambda: self.stage(st.conflicts)),
            ]))
        if st.staged:
            box.append(ChangeSection(self, "staged", tr("Modifications indexées"), st.staged, [
                _mini_button("list-remove-symbolic", tr("Tout retirer de l'index"), self.unstage_all),
            ]))
        changes = sorted(st.unstaged + st.untracked, key=lambda c: c.path.lower())
        if changes:
            box.append(ChangeSection(self, "changes", tr("Modifications"), changes, [
                _mini_button("edit-undo-symbolic", tr("Annuler toutes les modifications"), lambda: self.discard(changes)),
                _mini_button("list-add-symbolic", tr("Tout indexer"), self.stage_all),
            ]))
        if not st.has_changes:
            label = Gtk.Label(label=tr("Aucune modification"), xalign=0, margin_start=14, margin_top=8)
            label.add_css_class("dim-label")
            box.append(label)
            box.append(LogoArea(size=30, faded=True))

    # -- message de commit ------------------------------------------------- #

    def _message_text(self):
        buf = self.message.get_buffer()
        return buf.get_text(buf.get_start_iter(), buf.get_end_iter(), False)

    def _update_placeholder(self):
        empty = not self._message_text()
        self.placeholder.set_visible(empty)
        st = self.project.status if self.project else None
        branch = st.branch if st and st.branch else "HEAD"
        self.placeholder.set_label(tr("Message (Ctrl+Entrée : commit sur « {branch} »)", branch=display_ref(branch)))

    def _on_message_key(self, _controller, keyval, _keycode, state):
        if keyval in (Gdk.KEY_Return, Gdk.KEY_KP_Enter) and state & Gdk.ModifierType.CONTROL_MASK:
            self.commit()
            return True
        return False

    def _on_changes_key(self, _controller, keyval, _keycode, state):
        mods = state & (Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SUPER_MASK)
        if mods or keyval != Gdk.KEY_e:
            return False
        widget = self.window.get_focus()
        while widget is not None and widget is not self.changes_box:
            if isinstance(widget, ChangeRow):
                self.window.open_change_in_editor(widget.change)
                return True
            widget = widget.get_parent()
        return False

    def focus_message(self):
        self.set_tab("changes")
        if self.stack.get_visible_child_name() == "repo":
            self.message.grab_focus()

    def has_ai(self):
        return self._has_ai

    def open_branches(self):
        self.set_tab("changes")
        if self.stack.get_visible_child_name() == "repo":
            self.branch_button.popup()

    def focus_changes(self):
        """Met le focus sur la vue active (modifications, arborescence ou Markdown)."""
        if self._active_tab == "files":
            self.files_view.focus_view()
            return
        if self._active_tab == "markdown":
            self.md_view.focus_view()
            return
        if self.stack.get_visible_child_name() != "repo":
            return
        section = self.changes_box.get_first_child()
        while section is not None:
            if isinstance(section, ChangeSection):
                row = section.list.get_row_at_index(0)
                if row is not None and section.list.get_visible():
                    row.grab_focus()
                    return
            section = section.get_next_sibling()
        self.message.grab_focus()

    def adjust_graph(self, delta):
        """Agrandit (delta > 0) ou réduit le graphe."""
        if self._layout_mode != "paned":
            return
        height = self.vpaned.get_height()
        position = self.vpaned.get_position() - delta
        if height > 120:
            position = max(60, min(position, height - 60))
        else:
            position = max(60, position)
        self.vpaned.set_position(position)
        self._graph_split = position

    # -- opérations ---------------------------------------------------------- #

    def _set_busy(self, delta):
        self._busy = max(0, self._busy + delta)
        if self._busy:
            self.spinner.start()
        else:
            self.spinner.stop()
        self.commit_button.set_sensitive(self._busy == 0)

    def run_git(self, description, func, success=None, on_done=None, project=None):
        project = self.project if project is None else project
        if project is None or project not in self.window.projects:
            return
        repo = project.repo
        self._set_busy(1)

        def work():
            with repo.lock:
                return func()

        def done(result, error):
            self._set_busy(-1)
            if error is not None:
                self.window.show_error(tr("{op} : échec", op=description), str(error))
            else:
                if success:
                    self.window.toast(success)
                if on_done:
                    on_done(result)
            self.window.git_ctl.request(project, 0)

        run_async(work, done)

    def stage(self, changes):
        if self.project is None:
            return
        repo = self.project.repo
        paths = [p for c in changes for p in c.paths]
        self.run_git(tr("Indexation"), lambda: repo.stage(paths))

    def unstage(self, changes):
        if self.project is None:
            return
        repo = self.project.repo
        paths = [p for c in changes for p in c.paths]
        self.run_git(tr("Retrait de l'index"), lambda: repo.unstage(paths))

    def stage_all(self):
        if self.project is None:
            return
        repo = self.project.repo
        self.run_git(tr("Indexation"), repo.stage_all)

    def unstage_all(self):
        if self.project is None:
            return
        repo = self.project.repo
        self.run_git(tr("Retrait de l'index"), repo.unstage_all)

    def discard(self, changes):
        project = self.project
        if project is None:
            return
        changes = [c for c in changes if c.group in ("unstaged", "untracked")]
        if not changes:
            return
        untracked = [c for c in changes if c.group == "untracked"]
        if len(changes) == 1:
            change = changes[0]
            heading = tr("Annuler les modifications de « {name} » ?", name=safe_text(change.path))
            body = tr("Le fichier non suivi sera supprimé définitivement.") if untracked else tr("Les modifications non indexées seront perdues.")
        else:
            heading = tr("Annuler les modifications de {n} fichiers ?", n=len(changes))
            if untracked:
                body = tr_n(
                    "Les modifications non indexées seront perdues. {n} fichier non suivi sera supprimé définitivement.",
                    "Les modifications non indexées seront perdues. {n} fichiers non suivis seront supprimés définitivement.",
                    len(untracked),
                )
            else:
                body = tr("Les modifications non indexées seront perdues.")
        repo = project.repo
        self.window.confirm(
            heading,
            body,
            tr("Annuler les modifications"),
            lambda: self.run_git(tr("Annulation"), lambda: repo.discard(changes), project=project),
        )

    def open_diff(self, change):
        project = self.project
        if project is None:
            return
        repo = project.repo
        name = os.path.basename(safe_text(change.path))
        if change.group == "staged":
            title = tr("{name} (indexé)", name=name)
        elif change.group == "untracked":
            title = tr("{name} (nouveau)", name=name)
        elif change.group == "conflict":
            title = tr("{name} (conflit)", name=name)
        else:
            title = name
        self.window.open_document(
            f"diff:{change.group}:{change.path}",
            title,
            f"{safe_text(change.path)} — {change.label}",
            lambda: repo.diff_change(change),
            on_edit=lambda c=change: self.window.open_change_in_editor(c),
        )

    def commit(self, push=False, amend=False):
        project = self.project
        st = project.status if project else None
        if st is None or self._busy:
            return
        submitted = self._message_text()
        message = submitted.strip()
        if st.conflicts:
            self.window.toast(tr("Résous et indexe d'abord les conflits"))
            return
        if not message and not amend:
            self.window.toast(tr("Écris d'abord un message de commit"))
            self.message.grab_focus()
            return
        stage_all = not st.staged and not amend
        if stage_all and not (st.unstaged or st.untracked):
            self.window.toast(tr("Rien à committer"))
            return
        repo = project.repo

        def work():
            out = repo.commit(message, amend=amend, stage_all=stage_all)
            if push:
                repo.push()
            return out

        def done(_result):
            self._replace_draft(project, submitted, "")

        if amend and push:
            success = tr("Commit modifié et poussé")
        elif amend:
            success = tr("Commit modifié")
        elif push:
            success = tr("Commit créé et poussé")
        else:
            success = tr("Commit créé")
        self.run_git(tr("Commit"), work, success=success, on_done=done)

    def network(self, label, method):
        project = self.project
        if project is None:
            return
        operation = getattr(project.repo, method)
        title = tr(label)
        self._network_busy += 1
        self.sync_button.set_sensitive(False)
        self._set_busy(1)

        def done(_result, error):
            self._set_busy(-1)
            self._network_busy = max(0, self._network_busy - 1)
            self.sync_button.set_sensitive(self._network_busy == 0)
            if error is not None:
                message = str(error)
                if "terminal prompts disabled" in message or "Permission denied" in message or "could not read Username" in message:
                    message += "\n\n" + tr("Authentification requise : lance la commande une fois dans un terminal pour enregistrer tes identifiants.")
                self.window.show_error(tr("{op} : échec", op=title), message)
            else:
                self.window.toast(tr("{op} terminé", op=title))
            self.window.git_ctl.request(project, 0)

        def work():
            if method in ("fetch", "push"):
                return operation()
            # Pull et sync changent les fichiers comme les autres écritures.
            with project.repo.lock:
                return operation()

        run_async(work, done)

    def _init_repo(self):
        project = self.project
        if project is None:
            return
        self.run_git(tr("Initialisation"), project.repo.init, success=tr("Dépôt git initialisé"), project=project)

    def _abort_operation(self):
        project = self.project
        st = project.status if project else None
        if not st or not st.operation:
            return
        op = st.operation
        repo = project.repo
        self.window.confirm(
            tr("Abandonner le {op} ?", op=op),
            tr("Le dépôt reviendra à son état d'avant l'opération."),
            tr("Abandonner"),
            lambda: self.run_git(tr("Abandon du {op}", op=op), lambda: repo.abort_operation(op), project=project),
        )

    def _continue_operation(self):
        project = self.project
        st = project.status if project else None
        if st and st.operation:
            op = st.operation
            repo = project.repo
            self.run_git(tr("Poursuite du {op}", op=op), lambda: repo.continue_operation(op), project=project)

    # -- message généré ------------------------------------------------------ #

    def _replace_draft(self, project, expected, replacement):
        # L'utilisateur peut continuer à écrire ou passer sur un autre projet
        # pendant un hook de commit ou la génération d'un message.
        current = self._message_text() if self.project is project else project.draft
        if current != expected:
            return False
        project.draft = replacement
        if self.project is project:
            self.message.get_buffer().set_text(replacement)
        return True

    def generate_message(self):
        project = self.project
        if self._ai_busy or project is None or not project.repo.is_repo:
            return
        repo = project.repo
        submitted = self._message_text()
        command = self.window.settings.get("commit_message_command")
        self._ai_busy = True
        self.ai_button.set_sensitive(False)
        self.ai_button.set_child(Adw.Spinner() if hasattr(Adw, "Spinner") else Gtk.Spinner(spinning=True))

        def work():
            diff = repo.diff_for_message()
            if not diff.strip():
                raise GitError(tr("Aucune modification à décrire."))
            subjects = repo.recent_subjects()
            subjects_text = "\n".join(f"- {s}" for s in subjects) or tr("(aucun commit pour l'instant)")
            prompt = commit_prompt() + subjects_text + "\n"
            if command:
                try:
                    argv = shlex.split(command) if isinstance(command, str) else list(command)
                except ValueError as exc:
                    raise GitError(str(exc)) from None
                argv = [str(a) for a in argv if a is not None]
                if not argv:
                    raise GitError(tr("La génération a échoué."))
                payload = prompt + "\n\n" + diff
            else:
                # Consigne en prompt système, diff sur l'entrée standard, aucun outil.
                # `--tools` accepte plusieurs valeurs : il doit rester en dernier.
                argv = [
                    "claude", "-p", "--model", "haiku", "--no-session-persistence",
                    "--system-prompt", prompt, "--tools", "",
                ]
                payload = diff
            try:
                proc = subprocess.Popen(
                    argv,
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    cwd=repo.root,
                    start_new_session=True,
                )
            except OSError as exc:
                raise GitError(str(exc)) from None
            try:
                stdout, stderr = proc.communicate(payload.encode("utf-8"), timeout=180)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except OSError:
                    proc.kill()
                try:
                    proc.communicate(timeout=5)
                except Exception:
                    pass
                raise GitError(tr("{label} : délai dépassé ({secs} s).", label=argv[0], secs=180)) from None
            if proc.returncode != 0:
                raise GitError((stderr or stdout).decode("utf-8", "replace").strip() or tr("La génération a échoué."))
            text = stdout.decode("utf-8", "replace").strip()
            if text.startswith("```"):
                text = text.strip("`").split("\n", 1)[-1].strip()
            return text

        def done(text, error):
            self._ai_busy = False
            self.ai_button.set_child(None)
            self.ai_button.set_icon_name("sidetty-sparkle-symbolic")
            self.ai_button.set_sensitive(True)
            if error is not None:
                self.window.show_error(tr("Génération du message"), str(error))
                return
            if text and not self._replace_draft(project, submitted, text) and self.project is project:
                self.window.toast(tr("Brouillon modifié, message généré ignoré."))

        run_async(work, done)
