"""Liste des projets (dossiers) en haut de la barre latérale."""

from gi.repository import Gdk, Gtk, Pango

from ...config import safe_int
from ...git import display_ref
from ...git import worktree as worktree_mod
from ...i18n import N_, tr, tr_n
from ...util import relative_time, safe_text, shorten_home

ACTIVITY_CLASSES = {
    "running": ("activity-running", N_("Un terminal produit de la sortie")),
    "done": ("activity-done", N_("Nouvelle sortie depuis ta dernière visite")),
    "bell": ("activity-bell", N_("Un terminal demande ton attention")),
}


class ProjectRow(Gtk.ListBoxRow):
    __gtype_name__ = "SidettyProjectRow"

    def __init__(self, project, panel):
        super().__init__()
        self.project = project
        self.add_css_class("project-row")

        self.box = Gtk.Box(spacing=8, margin_start=6, margin_end=2, margin_top=3, margin_bottom=3)
        icon = Gtk.Image(icon_name="folder-symbolic")
        texts = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, hexpand=True, valign=Gtk.Align.CENTER)
        self.name = Gtk.Label(label=safe_text(project.name), xalign=0, ellipsize=Pango.EllipsizeMode.END)
        self.name.add_css_class("project-name")
        self.sub = Gtk.Label(xalign=0, ellipsize=Pango.EllipsizeMode.END)
        self.sub.add_css_class("dim-label")
        self.sub.add_css_class("caption")
        texts.append(self.name)
        texts.append(self.sub)

        self.dot = Gtk.Box(valign=Gtk.Align.CENTER, visible=False)
        self.dot.add_css_class("activity-dot")
        self.agents_badge = Gtk.Label(valign=Gtk.Align.CENTER, visible=False)
        self.agents_badge.add_css_class("count-badge")
        self.agents_badge.add_css_class("agents-badge")
        self.count = Gtk.Label(valign=Gtk.Align.CENTER, visible=False)
        self.count.add_css_class("count-badge")

        close = Gtk.Button(icon_name="window-close-symbolic", valign=Gtk.Align.CENTER, tooltip_text=tr("Retirer de la liste"))
        close.add_css_class("flat")
        close.add_css_class("circular")
        close.add_css_class("row-close")
        close.connect("clicked", lambda *_: panel.window.remove_project(project))

        for widget in (icon, texts, self.dot, self.agents_badge, self.count, close):
            self.box.append(widget)
        self.panel = panel
        self.set_child(self.box)
        self.set_tooltip_text(safe_text(shorten_home(project.path)))

        # Menu du projet : clic droit, ou Maj+F10 / touche Menu quand la ligne a le focus.
        right_click = Gtk.GestureClick(button=Gdk.BUTTON_SECONDARY)
        right_click.connect("pressed", self._on_right_click)
        self.add_controller(right_click)
        keys = Gtk.ShortcutController()
        keys.add_shortcut(
            Gtk.Shortcut.new(
                Gtk.ShortcutTrigger.parse_string("<Shift>F10|Menu"),
                Gtk.CallbackAction.new(lambda *_: self._open_menu(self.get_width() // 2, self.get_height() // 2) or True),
            )
        )
        self.add_controller(keys)
        self.refresh()

    def _on_right_click(self, gesture, _n_press, x, y):
        gesture.set_state(Gtk.EventSequenceState.CLAIMED)
        self._open_menu(x, y)

    def _open_menu(self, x, y):
        self.panel.window.show_project_menu(self.project, self, x, y)

    def refresh(self):
        project = self.project
        main_repo = getattr(project, "worktree_of", None)
        is_child_wt = bool(main_repo) and any(p.path == main_repo for p in self.panel.window.projects)
        self.box.set_margin_start(22 if is_child_wt else 6)
        name = safe_text(project.name)
        self.name.set_label(f"⎇ {name}" if is_child_wt else name)
        st = project.status
        if not project.repo.discovered:
            self.sub.set_label("…")
        elif not project.repo.is_repo:
            self.sub.set_label(tr("pas de dépôt git"))
        elif st is None:
            self.sub.set_label("…")
        elif st.detached:
            self.sub.set_label(tr("HEAD détachée · {sha}", sha=st.oid[:7] if st.oid else ""))
        else:
            extra = ""
            if st.ahead or st.behind:
                extra = f"  ↓{st.behind} ↑{st.ahead}"
            self.sub.set_label(f"{display_ref(st.branch)}{extra}")
        total = st.total if st else 0
        self.count.set_visible(total > 0)
        self.count.set_label(str(total))
        self.count.set_tooltip_text(tr_n("{n} fichier modifié", "{n} fichiers modifiés", total))

        active_agents = getattr(project, "active_agents", 0)
        show_badge = active_agents > 0 and self.panel.window.active is not project
        self.agents_badge.set_visible(show_badge)
        if show_badge:
            self.agents_badge.set_label(f"⚙ {active_agents}")
            self.agents_badge.set_tooltip_text(tr_n("{n} agent actif", "{n} agents actifs", active_agents))

        for css, _tip in ACTIVITY_CLASSES.values():
            self.dot.remove_css_class(css)
        activity = ACTIVITY_CLASSES.get(project.activity)
        self.dot.set_visible(activity is not None)
        if activity:
            css, tip = activity
            self.dot.add_css_class(css)
            self.dot.set_tooltip_text(tr(tip))


# Ordre de priorité des pastilles d'un groupe de worktrees replié.
_ACTIVITY_RANK = {"bell": 3, "running": 2, "done": 1}


def most_urgent_activity(projects):
    """Activité la plus importante des projets : cloche, puis sortie en cours, puis terminée."""
    return max((p.activity for p in projects if p.activity), key=lambda a: _ACTIVITY_RANK.get(a, 0), default=None)


class WorktreeGroupRow(Gtk.ListBoxRow):
    """Ligne « worktrees (n) » sous un dépôt qui en a au moins deux : un clic les déroule."""

    __gtype_name__ = "SidettyWorktreeGroupRow"

    def __init__(self, main, panel):
        super().__init__()
        self.main = main
        self.panel = panel
        self.add_css_class("project-row")
        self.add_css_class("worktree-group-row")
        box = Gtk.Box(spacing=6, margin_start=22, margin_end=8, margin_top=2, margin_bottom=2)
        self.chevron = Gtk.Label(label="▸")
        self.chevron.add_css_class("card-chevron")
        self.label = Gtk.Label(xalign=0, hexpand=True)
        self.label.add_css_class("dim-label")
        self.dot = Gtk.Box(valign=Gtk.Align.CENTER, visible=False)
        self.dot.add_css_class("activity-dot")
        for widget in (self.chevron, self.label, self.dot):
            box.append(widget)
        self.set_child(box)

    def refresh(self, count, expanded):
        self.chevron.set_label("▾" if expanded else "▸")
        self.label.set_label(tr("worktrees ({n})", n=count))
        self.set_tooltip_text(tr("Replier les worktrees") if expanded else tr("Afficher les worktrees"))
        # Replié : pastille si un des worktrees travaille, a fini ou sonne.
        kids = [p for p in self.panel.window.projects if p.worktree_of == self.main]
        activity = most_urgent_activity(kids)
        for css, _tip in ACTIVITY_CLASSES.values():
            self.dot.remove_css_class(css)
        shown = ACTIVITY_CLASSES.get(activity) if not expanded else None
        self.dot.set_visible(shown is not None)
        if shown:
            self.dot.add_css_class(shown[0])


class BranchGroupRow(Gtk.ListBoxRow):
    """Ligne « branches (n) » sous un dépôt qui a au moins deux branches locales : un clic les
    déroule."""

    __gtype_name__ = "SidettyBranchGroupRow"

    def __init__(self, main, panel):
        super().__init__()
        self.main = main
        self.panel = panel
        self.add_css_class("project-row")
        self.add_css_class("worktree-group-row")
        box = Gtk.Box(spacing=6, margin_start=22, margin_end=8, margin_top=2, margin_bottom=2)
        self.chevron = Gtk.Label(label="▸")
        self.chevron.add_css_class("card-chevron")
        self.label = Gtk.Label(xalign=0, hexpand=True)
        self.label.add_css_class("dim-label")
        box.append(self.chevron)
        box.append(self.label)
        self.set_child(box)

    def refresh(self, count, expanded):
        self.chevron.set_label("▾" if expanded else "▸")
        self.label.set_label(tr("branches ({n})", n=count))
        self.set_tooltip_text(tr("Replier les branches") if expanded else tr("Afficher les branches"))


class BranchItemRow(Gtk.ListBoxRow):
    """Une branche locale sous son dépôt : ✓ celle du dossier du dépôt, ⎇ celle qu'un worktree a
    ouverte. Un clic l'ouvre (dépôt, worktree, ou nouveau worktree), sans jamais basculer le
    dossier ; le clic droit propose aussi la bascule."""

    __gtype_name__ = "SidettyBranchItemRow"

    def __init__(self, main, branch, panel):
        super().__init__()
        self.main = main
        self.branch = branch
        self.panel = panel
        self.add_css_class("project-row")
        self.add_css_class("branch-item-row")
        self.box = Gtk.Box(spacing=6, margin_start=34, margin_end=8, margin_top=1, margin_bottom=1)
        self.check = Gtk.Image(icon_name="object-select-symbolic")
        self.name = Gtk.Label(xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.MIDDLE)
        self.extra = Gtk.Label(valign=Gtk.Align.CENTER, ellipsize=Pango.EllipsizeMode.END, max_width_chars=14)
        for widget in (self.check, self.name, self.extra):
            self.box.append(widget)
        self.set_child(self.box)

        right_click = Gtk.GestureClick(button=Gdk.BUTTON_SECONDARY)
        right_click.connect("pressed", self._on_right_click)
        self.add_controller(right_click)
        keys = Gtk.ShortcutController()
        keys.add_shortcut(
            Gtk.Shortcut.new(
                Gtk.ShortcutTrigger.parse_string("<Shift>F10|Menu"),
                Gtk.CallbackAction.new(lambda *_: self._open_menu(self.get_width() // 2, self.get_height() // 2) or True),
            )
        )
        self.add_controller(keys)
        self.refresh(branch)

    def _on_right_click(self, gesture, _n_press, x, y):
        gesture.set_state(Gtk.EventSequenceState.CLAIMED)
        self._open_menu(x, y)

    def _open_menu(self, x, y):
        self.panel.window.show_branch_menu(self.main, self.branch.name, self, x, y)

    def refresh(self, branch):
        self.branch = branch
        shown = display_ref(branch.name)
        self.check.set_opacity(1 if branch.current else 0)
        self.name.set_label(shown)
        for css in ("heading", "dim-label"):
            self.name.remove_css_class(css)
            self.extra.remove_css_class(css)
        self.extra.remove_css_class("count-badge")
        self.extra.remove_css_class("caption")
        if branch.current:
            self.name.add_css_class("heading")
            self.extra.set_label("")
            tip = tr("{name} : branche du dossier du dépôt", name=shown)
        elif branch.worktree_path:
            wt_name = safe_text(branch.worktree_path.rstrip("/").rsplit("/", 1)[-1] or branch.worktree_path)
            self.extra.set_label(f"⎇ {wt_name}")
            self.extra.add_css_class("count-badge")
            tip = tr("{name} : ouverte dans le worktree {path}", name=shown, path=safe_text(shorten_home(branch.worktree_path)))
        else:
            self.extra.set_label(relative_time(branch.date, short=True) if branch.date else "")
            self.extra.add_css_class("dim-label")
            self.extra.add_css_class("caption")
            tip = tr("{name} : un clic l'ouvre dans un nouveau worktree", name=shown)
        self.set_tooltip_text(tip)


class ProjectsPanel(Gtk.Box):
    __gtype_name__ = "SidettyProjectsPanel"

    def __init__(self, window):
        super().__init__(orientation=Gtk.Orientation.VERTICAL)
        self.window = window
        self.rows = {}
        self.groups = {}  # dépôt -> WorktreeGroupRow
        self.branch_groups = {}  # dépôt -> BranchGroupRow
        self.branch_rows = {}  # (dépôt, branche) -> BranchItemRow
        self._collapsed = False

        header = Gtk.Box(spacing=4)
        header.add_css_class("section-header")
        self.toggle_btn = Gtk.Button(hexpand=True)
        self.toggle_btn.add_css_class("flat")
        self.toggle_btn.add_css_class("card-header-toggle")
        toggle_box = Gtk.Box(spacing=4)
        self.chevron = Gtk.Label(label="▾")
        self.chevron.add_css_class("card-chevron")
        self.title_label = Gtk.Label(label=tr("PROJETS"), xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        self.title_label.add_css_class("section-title")
        toggle_box.append(self.chevron)
        toggle_box.append(self.title_label)
        self.toggle_btn.set_child(toggle_box)
        self.toggle_btn.connect("clicked", lambda *_: window.toggle_card("projects"))

        add = Gtk.Button(icon_name="list-add-symbolic", tooltip_text=tr("Ajouter un dossier (Ctrl+Maj+O)"))
        add.set_action_name("win.add-project")
        add.add_css_class("flat")
        add.add_css_class("mini-button")
        header.append(self.toggle_btn)
        header.append(add)

        self.list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.SINGLE)
        self.list.add_css_class("navigation-sidebar")
        self.list.add_css_class("project-list")
        self.list.connect("row-activated", self._on_row_activated)

        self.scroller = Gtk.ScrolledWindow(
            hscrollbar_policy=Gtk.PolicyType.NEVER,
            propagate_natural_height=True,
            min_content_height=48,
            max_content_height=230,
            vexpand=True,
        )
        self.scroller.set_child(self.list)
        self.append(header)
        # Garder le titre au-dessus du séparateur. Quand la liste est repliée,
        # Gtk.Paned masque aussi sa poignée et rend la place aux cartes suivantes.
        self.split = Gtk.Paned(orientation=Gtk.Orientation.VERTICAL, wide_handle=True, vexpand=True)
        self.split.add_css_class("projects-split")
        self.split.set_start_child(self.scroller)
        self.split.set_resize_start_child(False)
        self.split.set_resize_end_child(True)
        self.split.set_shrink_start_child(False)
        self.split.set_shrink_end_child(False)
        self._height = safe_int(window.state.get("projects_height"), None, min_value=48, max_value=16384)
        self._applying_height = False
        self.append(self.split)
        self.split.connect("notify::position", self._position_changed)
        self.split.connect("notify::max-position", self._apply_height)
        adjustment = self.scroller.get_vadjustment()
        adjustment.connect("changed", self._apply_height)
        adjustment.connect("changed", self._reveal_selection)

    def preferred_height(self):
        return self._height

    def _target_height(self):
        natural = self._height
        if natural is None:
            _, natural, _, _ = self.scroller.measure(Gtk.Orientation.VERTICAL, -1)
        limits = self.split.props
        return max(limits.min_position, min(natural, limits.max_position or 16384))

    def _apply_height(self, *_args):
        if self._collapsed or not self.split.props.max_position:
            return
        # Le mode automatique suit la liste. Le redimensionnement de la fenêtre
        # peut contraindre la hauteur sans écraser le choix de l'utilisateur.
        self._applying_height = True
        try:
            self.split.set_position(self._target_height())
        finally:
            self._applying_height = False

    def _position_changed(self, *_args):
        if self._collapsed or self._applying_height or not self.split.props.position_set:
            return
        position = self.split.get_position()
        if position != self._target_height():
            self._height = position

    def adjust_height(self, delta):
        current = self.split.get_position() or self._target_height()
        self._height = max(48, min(current + delta, self.split.props.max_position or 16384)) if delta else None
        self._apply_height()

    def _reveal_selection(self, adjustment):
        row = self.list.get_selected_row()
        if row is None or not row.get_visible() or row.get_height() <= 0:
            return
        rect = row.get_allocation()
        adjustment.clamp_page(rect.y, rect.y + rect.height)

    def _on_row_activated(self, _list, row):
        if isinstance(row, WorktreeGroupRow):
            self.window.toggle_worktree_group(row.main)
        elif isinstance(row, BranchGroupRow):
            self.window.toggle_branch_group(row.main)
        elif isinstance(row, BranchItemRow):
            self.window.run_branch_action(row.main, row.branch.name)
        else:
            self.window.activate_project(row.project)

    def _relayout(self):
        """Range les lignes : chaque dépôt, sa ligne « worktrees (n) » s'il en a au moins deux,
        puis ses worktrees, masqués quand le groupe est replié."""
        projects = [p for p in self.window.projects if p.path in self.rows]
        branches = self.window.project_branches()
        expanded = set(self.window.expanded_branches())
        rows = worktree_mod.project_rows(
            [(p.path, p.worktree_of) for p in projects],
            self.window.expanded_worktrees(),
            {main: [b.name for b in items] for main, items in branches.items()},
            expanded,
        )
        by_name = {main: {b.name: b for b in items} for main, items in branches.items() if main in expanded}
        order = []
        mains = set()
        branch_mains = set()
        branch_keys = set()
        for row in rows:
            if row[0] == "project":
                order.append(self.rows[projects[row[1]].path])
                continue
            if row[0] == "branches":
                _kind, main, count, expanded = row
                branch_mains.add(main)
                group = self.branch_groups.get(main)
                if group is None:
                    group = self.branch_groups[main] = BranchGroupRow(main, self)
                group.refresh(count, expanded)
                order.append(group)
                continue
            if row[0] == "branch":
                _kind, main, name = row
                branch = by_name[main][name]
                key = (main, name)
                branch_keys.add(key)
                item = self.branch_rows.get(key)
                if item is None:
                    item = self.branch_rows[key] = BranchItemRow(main, branch, self)
                else:
                    item.refresh(branch)
                order.append(item)
                continue
            _kind, main, count, expanded = row
            mains.add(main)
            group = self.groups.get(main)
            if group is None:
                group = self.groups[main] = WorktreeGroupRow(main, self)
            group.refresh(count, expanded)
            order.append(group)
        for main in [m for m in self.groups if m not in mains]:
            group = self.groups.pop(main)
            if group.get_parent() is not None:
                self.list.remove(group)
        for main in [m for m in self.branch_groups if m not in branch_mains]:
            group = self.branch_groups.pop(main)
            if group.get_parent() is not None:
                self.list.remove(group)
        for key in [k for k in self.branch_rows if k not in branch_keys]:
            item = self.branch_rows.pop(key)
            if item.get_parent() is not None:
                self.list.remove(item)
        visible = set(map(id, order))
        hidden = [r for p in projects if id(r := self.rows[p.path]) not in visible]
        for widget in order:
            widget.set_visible(True)
        for widget in hidden:
            widget.set_visible(False)
        wanted = order + hidden
        current = []
        index = 0
        while (child := self.list.get_row_at_index(index)) is not None:
            current.append(child)
            index += 1
        if current != wanted:
            selected = self.list.get_selected_row()
            for child in current:
                self.list.remove(child)
            for widget in wanted:
                self.list.append(widget)
            if selected is not None and selected.get_parent() is self.list and selected.get_visible():
                self.list.select_row(selected)

    def _refresh_header(self):
        self.chevron.set_label("▸" if self._collapsed else "▾")
        if self._collapsed:
            self.title_label.set_label(tr("Projets ({n})", n=len(self.rows)))
        else:
            self.title_label.set_label(tr("PROJETS"))

    def set_collapsed(self, collapsed):
        self._collapsed = bool(collapsed)
        self.scroller.set_visible(not self._collapsed)
        self._apply_height()
        self._refresh_header()

    def add(self, project, index=None):
        row = ProjectRow(project, self)
        self.rows[project.path] = row
        self.list.append(row)  # rangé à sa place par refresh_all()
        self._refresh_header()
        self.refresh_all()

    def remove(self, project):
        row = self.rows.pop(project.path, None)
        if row is not None:
            self.list.remove(row)
        self._refresh_header()
        self.refresh_all()

    def refresh_all(self):
        self._relayout()
        for row in self.rows.values():
            row.refresh()
        # Quand la liste raccourcit et tient déjà dans le cadre, son ajustement
        # de défilement ne change pas. Recalculer aussi après retrait ou repli.
        if self._height is None:
            self._apply_height()

    def update(self, project):
        row = self.rows.get(project.path)
        if row is not None:
            row.refresh()
        group = self.groups.get(project.worktree_of) if project.worktree_of else None
        if group is not None:
            kids = sum(1 for p in self.window.projects if p.worktree_of == project.worktree_of)
            group.refresh(kids, project.worktree_of in self.window.expanded_worktrees())

    def select(self, project):
        row = self.rows.get(project.path)
        if row is None:
            return
        # Worktree d'un groupe replié : on déplie le groupe pour le montrer.
        if not row.get_visible() and project.worktree_of in self.groups:
            self.window.toggle_worktree_group(project.worktree_of)
        self.list.select_row(row)
        self._reveal_selection(self.scroller.get_vadjustment())
