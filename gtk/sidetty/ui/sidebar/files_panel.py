"""Vues des onglets « Fichiers » (arborescence) et « Markdown » dans le panneau Git."""

from __future__ import annotations

import os
import time

from gi.repository import Gdk, Gio, GLib, GObject, Gtk, Pango

from ...files import editor as editor_mod
from ... import files as files_mod
from ...i18n import tr
from ...util import clear_box, relative_time, run_async, safe_text

POLL_INTERVAL_SECS = 3


class FileNode(GObject.Object):
    """Nœud de l'arborescence de fichiers (entrée, tronqué, illisible ou chargement)."""

    __gtype_name__ = "SidettyFileNode"

    def __init__(self, kind: str = "entry", entry: files_mod.DirEntryItem | None = None, truncated: int = 0):
        super().__init__()
        self.kind = kind  # entry | truncated | unreadable | loading
        self.entry = entry
        self.truncated = truncated
        self.children_store: Gio.ListStore | None = None

    @property
    def rel_path(self) -> str:
        return self.entry.rel_path if self.entry is not None else ""


class FilesTreeView(Gtk.Box):
    """Arborescence du projet avec Gtk.ListView + Gtk.TreeListModel + Gtk.TreeExpander."""

    __gtype_name__ = "SidettyFilesTreeView"

    def __init__(self, window):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, vexpand=True)
        self.window = window
        self.project = None
        self._active_tab = False
        self._inflight_token = None
        self._ignored: set[str] = set()
        self._file_status: dict[str, tuple[str, str]] = {}
        self._dirty_dirs: set[str] = set()
        self._dir_cache: dict[str, files_mod.DirListing] = {}
        self._stores_by_dir: dict[str, Gio.ListStore] = {}
        self._loading_dirs: set[str] = set()
        self._expanded_dirs: set[str] = set()
        # Lignes actuellement affichées : restylées sans reconstruire l'arbre quand seuls
        # les ignorés ou l'état git changent.
        self._bound: set[Gtk.TreeExpander] = set()

        self.root_store = Gio.ListStore(item_type=FileNode)
        self._stores_by_dir[""] = self.root_store
        self.tree_model = Gtk.TreeListModel.new(self.root_store, False, False, self._create_child_model)
        self.selection = Gtk.SingleSelection(model=self.tree_model, autoselect=False, can_unselect=True)

        factory = Gtk.SignalListItemFactory()
        factory.connect("setup", self._on_setup)
        factory.connect("bind", self._on_bind)
        factory.connect("unbind", self._on_unbind)

        self.list_view = Gtk.ListView(model=self.selection, factory=factory)
        self.list_view.set_single_click_activate(True)
        self.list_view.add_css_class("files-tree")
        self.list_view.connect("activate", self._on_activate)

        keys = Gtk.EventControllerKey()
        keys.connect("key-pressed", self._on_key_pressed)
        self.list_view.add_controller(keys)

        scroller = Gtk.ScrolledWindow(vexpand=True, hscrollbar_policy=Gtk.PolicyType.NEVER)
        scroller.set_child(self.list_view)
        self.append(scroller)

        GLib.timeout_add_seconds(POLL_INTERVAL_SECS, self._on_poll)

    # -- cycle de vie -------------------------------------------------------- #

    def set_project(self, project) -> None:
        self.project = project
        self._inflight_token = None
        self._ignored = set()
        self._dir_cache = {}
        self._loading_dirs = set()
        self._expanded_dirs = set()
        self._stores_by_dir = {"": self.root_store}
        self._sync_git_maps()
        self.root_store.remove_all()
        if project is not None and self._active_tab:
            self.refresh()

    def set_tab_visible(self, visible: bool) -> None:
        self._active_tab = visible
        if visible and self.project is not None:
            self.refresh()

    def update_git_status(self) -> None:
        self._sync_git_maps()
        if self._active_tab and self.project is not None:
            self._restyle_bound()

    def focus_view(self) -> None:
        self.list_view.grab_focus()

    def _sync_git_maps(self) -> None:
        project = self.project
        if project is not None and project.repo.is_repo and project.status is not None:
            self._file_status, self._dirty_dirs = files_mod.git_status_maps(
                project.path, project.repo.root, project.status
            )
        else:
            self._file_status, self._dirty_dirs = {}, set()

    # -- modèle d'arbre à la demande ----------------------------------------- #

    def _populate_store(self, store: Gio.ListStore, listing: files_mod.DirListing) -> None:
        nodes: list[FileNode] = []
        if listing.unreadable:
            nodes.append(FileNode(kind="unreadable"))
        else:
            for entry in listing.entries:
                nodes.append(FileNode(kind="entry", entry=entry))
            if listing.truncated > 0:
                nodes.append(FileNode(kind="truncated", truncated=listing.truncated))
        store.splice(0, store.get_n_items(), nodes)

    def _create_child_model(self, node: FileNode) -> Gio.ListModel | None:
        if node.kind != "entry" or node.entry is None or not node.entry.can_expand:
            return None
        rel_dir = node.entry.rel_path
        self._expanded_dirs.add(rel_dir)
        store = Gio.ListStore(item_type=FileNode)
        node.children_store = store
        self._stores_by_dir[rel_dir] = store
        cached = self._dir_cache.get(rel_dir)
        if cached is not None:
            self._populate_store(store, cached)
        else:
            store.append(FileNode(kind="loading"))
            self._load_dir_async(rel_dir, store)
        return store

    def _load_dir_async(self, rel_dir: str, store: Gio.ListStore) -> None:
        project = self.project
        if project is None or rel_dir in self._loading_dirs:
            return
        self._loading_dirs.add(rel_dir)
        proj_path = project.path

        def work():
            return files_mod.list_dir(proj_path, rel_dir)

        def done(listing, error):
            self._loading_dirs.discard(rel_dir)
            if self.project is not project or error is not None or listing is None:
                return
            self._dir_cache[rel_dir] = listing
            if self._stores_by_dir.get(rel_dir) is store:
                self._populate_store(store, listing)

        run_async(work, done)

    def _collect_expanded_paths(self) -> set[str]:
        expanded: set[str] = set()
        for i in range(self.tree_model.get_n_items()):
            row = self.tree_model.get_item(i)
            if row is not None and row.get_expanded():
                node = row.get_item()
                if isinstance(node, FileNode) and node.rel_path:
                    expanded.add(node.rel_path)
        return expanded

    def _selected_rel_path(self) -> str | None:
        row = self.selection.get_selected_item()
        if row is None:
            return None
        node = row.get_item()
        return node.rel_path if isinstance(node, FileNode) and node.rel_path else None

    def _restore_selection(self, target_path: str | None) -> None:
        if not target_path:
            return
        for i in range(self.tree_model.get_n_items()):
            row = self.tree_model.get_item(i)
            if row is not None:
                node = row.get_item()
                if isinstance(node, FileNode) and node.rel_path == target_path:
                    self.selection.set_selected(i)
                    return

    def _reexpand(self, expanded_paths: set[str]) -> None:
        if not expanded_paths:
            return
        # Parcours par profondeur croissante pour rouvrir les dossiers parents avant les enfants.
        ordered = sorted(expanded_paths, key=lambda p: p.count("/"))
        for target in ordered:
            for i in range(self.tree_model.get_n_items()):
                row = self.tree_model.get_item(i)
                if row is not None and row.is_expandable() and not row.get_expanded():
                    node = row.get_item()
                    if isinstance(node, FileNode) and node.rel_path == target:
                        row.set_expanded(True)
                        break

    def _restyle_bound(self) -> None:
        for expander in list(self._bound):
            node = getattr(expander, "_node", None)
            if node is not None:
                self._style_row(expander, node)

    def refresh(self) -> None:
        project = self.project
        if project is None or self._inflight_token is not None:
            return
        token = object()
        self._inflight_token = token
        proj_path = project.path
        is_repo = project.repo.is_repo
        expanded = self._collect_expanded_paths()
        dirs = [""] + sorted(expanded)

        def work():
            ignored = files_mod.git_ignored(proj_path) if is_repo else set()
            listings: dict[str, files_mod.DirListing] = {}
            removed: list[str] = []
            for d in dirs:
                if d and not os.path.isdir(os.path.join(proj_path, d)):
                    removed.append(d)
                    continue
                listings[d] = files_mod.list_dir(proj_path, d)
            return ignored, listings, removed

        def done(result, error):
            if self._inflight_token is token:
                self._inflight_token = None
            if self.project is not project or error is not None or result is None:
                return
            ignored, listings, removed = result
            unchanged = not removed and all(self._dir_cache.get(d) == listing for d, listing in listings.items())
            if unchanged:
                # Rien n'a bougé sur le disque : on garde l'arbre (défilement, focus, sélection).
                self._ignored = ignored
                self._sync_git_maps()
                self._restyle_bound()
                return
            selected = self._selected_rel_path()
            cur_expanded = self._collect_expanded_paths()
            for dead in removed:
                prefix = dead + "/"
                cur_expanded.discard(dead)
                cur_expanded = {p for p in cur_expanded if not p.startswith(prefix)}
                self._dir_cache.pop(dead, None)
                for key in [k for k in self._dir_cache if k.startswith(prefix)]:
                    self._dir_cache.pop(key, None)
            self._ignored = ignored
            self._dir_cache.update(listings)
            self._sync_git_maps()
            self._stores_by_dir = {"": self.root_store}
            root_listing = self._dir_cache.get("")
            if root_listing is not None:
                self._populate_store(self.root_store, root_listing)
                self._reexpand(cur_expanded)
                self._restore_selection(selected)

        run_async(work, done)

    def _on_poll(self) -> bool:
        if self.get_root() is None:
            return False
        if self._active_tab and self.window.is_active() and self.project is not None:
            self.refresh()
        return True

    # -- rendu des lignes ---------------------------------------------------- #

    def _on_setup(self, _factory, item) -> None:
        expander = Gtk.TreeExpander()
        box = Gtk.Box(spacing=6, margin_end=6)
        icon = Gtk.Image()
        name = Gtk.Label(xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        badge = Gtk.Label(xalign=1)
        box.append(icon)
        box.append(name)
        box.append(badge)
        expander.set_child(box)
        expander._icon = icon
        expander._name = name
        expander._badge = badge
        item.set_child(expander)

    def _on_bind(self, _factory, item) -> None:
        expander = item.get_child()
        row = item.get_item()
        node = row.get_item()
        expander.set_list_row(row)
        expander._node = node
        self._bound.add(expander)
        self._style_row(expander, node)

    def _on_unbind(self, _factory, item) -> None:
        expander = item.get_child()
        expander._node = None
        self._bound.discard(expander)

    def _style_row(self, expander: Gtk.TreeExpander, node: FileNode) -> None:
        icon = expander._icon
        name = expander._name
        badge = expander._badge

        for cls in ("dim-label", "status-code", "status-M", "status-A", "status-U", "status-D", "status-R", "status-C", "status-T", "status-conflict"):
            name.remove_css_class(cls)
            badge.remove_css_class(cls)
        badge.set_label("")
        badge.set_visible(False)

        if node.kind == "loading":
            icon.set_visible(False)
            name.set_label(tr("Chargement…"))
            name.add_css_class("dim-label")
            expander.set_tooltip_text(None)
            return
        if node.kind == "unreadable":
            icon.set_visible(False)
            name.set_label(tr("Dossier illisible"))
            name.add_css_class("dim-label")
            expander.set_tooltip_text(None)
            return
        if node.kind == "truncated":
            icon.set_visible(False)
            name.set_label(tr("… et {n} autres", n=node.truncated))
            name.add_css_class("dim-label")
            expander.set_tooltip_text(None)
            return

        entry = node.entry
        ignored = files_mod.is_ignored(entry.rel_path, self._ignored)
        icon.set_visible(True)
        if entry.is_dir:
            icon.set_from_icon_name("folder-symbolic")
            display = f"{safe_text(entry.name)} ↗" if entry.is_symlink else safe_text(entry.name)
            name.set_label(display)
            if not entry.is_symlink and entry.rel_path in self._dirty_dirs:
                badge.set_label("•")
                badge.add_css_class("dim-label")
                badge.set_visible(True)
        else:
            icon.set_from_icon_name("text-x-generic-symbolic")
            name.set_label(safe_text(entry.name))
            st = self._file_status.get(entry.rel_path)
            if st is not None:
                code, group = st
                badge.set_label(code)
                badge.add_css_class("status-code")
                badge.add_css_class("status-conflict" if group == "conflict" else f"status-{code}")
                badge.set_visible(True)
        if ignored:
            name.add_css_class("dim-label")
            icon.set_opacity(0.45)
        else:
            icon.set_opacity(0.85)
        expander.set_tooltip_text(safe_text(entry.rel_path))

    # -- interactions clavier / clic ----------------------------------------- #

    def _on_activate(self, _view, position: int) -> None:
        row = self.tree_model.get_item(position)
        if row is None:
            return
        node = row.get_item()
        if not isinstance(node, FileNode) or node.kind != "entry" or node.entry is None:
            return
        if node.entry.can_expand:
            row.set_expanded(not row.get_expanded())
        elif not node.entry.is_dir:
            self.window.open_preview(node.entry.rel_path)

    def _on_key_pressed(self, _controller, keyval, _keycode, state) -> bool:
        mods = state & (Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SUPER_MASK)
        if mods:
            return False
        pos = self.selection.get_selected()
        if pos == Gtk.INVALID_LIST_POSITION:
            return False
        row = self.tree_model.get_item(pos)
        if row is None:
            return False
        if keyval == Gdk.KEY_e:
            node = row.get_item()
            if (
                isinstance(node, FileNode)
                and node.kind == "entry"
                and node.entry is not None
                and not node.entry.is_dir
                and self.project is not None
            ):
                full_path = os.path.join(self.project.path, node.entry.rel_path)
                self.window.open_in_editor(editor_mod.Target(file=full_path))
                return True
            return False
        if keyval == Gdk.KEY_Right:
            if row.is_expandable():
                if not row.get_expanded():
                    row.set_expanded(True)
                elif pos + 1 < self.tree_model.get_n_items():
                    nxt = self.tree_model.get_item(pos + 1)
                    if nxt is not None and nxt.get_depth() > row.get_depth():
                        self.selection.set_selected(pos + 1)
                return True
        elif keyval == Gdk.KEY_Left:
            if row.is_expandable() and row.get_expanded():
                row.set_expanded(False)
                return True
            parent = row.get_parent()
            if parent is not None:
                for i in range(pos - 1, -1, -1):
                    if self.tree_model.get_item(i) is parent:
                        self.selection.set_selected(i)
                        break
                return True
        return False


class MarkdownDirRow(Gtk.ListBoxRow):
    """Dossier de l'onglet Markdown : flèche, nom, nombre de fichiers (pastille verte si un
    fichier récent est caché dans le dossier fermé)."""

    __gtype_name__ = "SidettyMarkdownDirRow"

    def __init__(self, directory: str, label: str, count: int, expanded: bool, fresh: bool):
        super().__init__()
        self.directory = directory
        self.expanded = expanded
        self.add_css_class("change-row")
        box = Gtk.Box(spacing=6, margin_start=6, margin_end=6, margin_top=3, margin_bottom=3)
        arrow = Gtk.Image.new_from_icon_name("pan-down-symbolic" if expanded else "pan-end-symbolic")
        name = Gtk.Label(label=safe_text(label), xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.START)
        name.add_css_class("heading")
        dot = Gtk.Label(label="●" if fresh else "", width_chars=1)
        if fresh:
            dot.add_css_class("md-fresh-dot")
        count_label = Gtk.Label(label=str(count), xalign=1)
        count_label.add_css_class("dim-label")
        count_label.add_css_class("caption")
        for widget in (arrow, name, dot, count_label):
            box.append(widget)
        self.set_child(box)
        self.set_tooltip_text(safe_text(label))


class MarkdownRow(Gtk.ListBoxRow):
    __gtype_name__ = "SidettyMarkdownRow"

    def __init__(self, md: files_mod.MdFile, now: int):
        super().__init__()
        self.md = md
        self.add_css_class("change-row")
        # Décalé sous la flèche de son dossier.
        box = Gtk.Box(spacing=6, margin_start=26, margin_end=6, margin_top=2, margin_bottom=2)

        fresh = (now - md.mtime) < files_mod.FRESH_SECS
        dot = Gtk.Label(label="●" if fresh else " ", width_chars=1)
        if fresh:
            dot.add_css_class("md-fresh-dot")

        name = Gtk.Label(label=safe_text(md.name), xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        date_label = Gtk.Label(label=relative_time(md.mtime, short=True), xalign=1)
        date_label.add_css_class("dim-label")
        date_label.add_css_class("caption")

        for widget in (dot, name, date_label):
            box.append(widget)
        self.set_child(box)
        self.set_tooltip_text(safe_text(md.rel_path))


class MarkdownListView(Gtk.Box):
    """Fichiers Markdown du projet groupés par dossier (`files.md_rows`) : un clic sur un dossier
    l'ouvre ou le ferme, un clic sur un fichier l'affiche dans l'aperçu."""

    __gtype_name__ = "SidettyMarkdownListView"

    def __init__(self, window):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, vexpand=True)
        self.window = window
        self.project = None
        self._active_tab = False
        self._inflight_token = None
        self._items: list[files_mod.MdFile] = []
        self._signature: tuple | None = None
        # Dossiers ouverts, par projet (gardés pendant la session).
        self._expanded: dict[str, set[str]] = {}

        self.list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.SINGLE)
        self.list.set_activate_on_single_click(True)
        self.list.add_css_class("change-list")
        self.list.connect("row-activated", self._on_row_activated)
        md_keys = Gtk.EventControllerKey()
        md_keys.connect("key-pressed", self._on_key_pressed)
        self.list.add_controller(md_keys)

        scroller = Gtk.ScrolledWindow(vexpand=True, hscrollbar_policy=Gtk.PolicyType.NEVER)
        scroller.set_child(self.list)

        empty = Gtk.Label(label=tr("Aucun fichier Markdown"), valign=Gtk.Align.START, xalign=0, margin_start=12, margin_top=10)
        empty.add_css_class("dim-label")

        loading = Gtk.Label(label=tr("Chargement…"), valign=Gtk.Align.START, xalign=0, margin_start=12, margin_top=10)
        loading.add_css_class("dim-label")

        self.stack = Gtk.Stack(vexpand=True)
        self.stack.add_named(loading, "loading")
        self.stack.add_named(empty, "empty")
        self.stack.add_named(scroller, "list")
        self.append(self.stack)

        GLib.timeout_add_seconds(POLL_INTERVAL_SECS, self._on_poll)

    def set_project(self, project) -> None:
        self.project = project
        self._inflight_token = None
        self._items = []
        self._signature = None
        clear_box(self.list)
        self.stack.set_visible_child_name("loading")
        if project is not None and self._active_tab:
            self.refresh()

    def set_tab_visible(self, visible: bool) -> None:
        self._active_tab = visible
        if visible and self.project is not None:
            self.refresh()

    def focus_view(self) -> None:
        row = self.list.get_selected_row() or self.list.get_row_at_index(0)
        if row is not None:
            row.grab_focus()
        else:
            self.list.grab_focus()

    def refresh(self) -> None:
        project = self.project
        if project is None or self._inflight_token is not None:
            return
        token = object()
        self._inflight_token = token
        proj_path = project.path
        is_repo = project.repo.is_repo

        def work():
            return files_mod.list_markdown_files(proj_path, is_repo)

        def done(items, error):
            if self._inflight_token is token:
                self._inflight_token = None
            if self.project is not project:
                return
            if error is not None or items is None:
                if self._signature is None:
                    self.stack.set_visible_child_name("empty")
                return
            now = int(time.time())
            # Signature de ce qui est affiché (dates relatives et pastilles comprises) : la liste
            # n'est reconstruite que si elle change, pour garder défilement, focus et sélection.
            signature = tuple(
                (md.rel_path, md.mtime_ns, relative_time(md.mtime, short=True), (now - md.mtime) < files_mod.FRESH_SECS)
                for md in items
            )
            if signature == self._signature:
                return
            self._signature = signature
            self._items = items
            self._render()

        run_async(work, done)

    def _on_poll(self) -> bool:
        if self.get_root() is None:
            return False
        if self._active_tab and self.window.is_active() and self.project is not None:
            self.refresh()
        return True

    def _expanded_dirs(self) -> set[str]:
        return self._expanded.setdefault(self.project.path, set()) if self.project is not None else set()

    @staticmethod
    def _row_key(row) -> str | None:
        if isinstance(row, MarkdownDirRow):
            return f"{row.directory}/"
        if isinstance(row, MarkdownRow):
            return row.md.rel_path
        return None

    def _render(self, select_key: str | None = None, focus: bool = False) -> None:
        """Reconstruit la liste (dossiers et fichiers des dossiers ouverts) en gardant la sélection."""
        selected = self.list.get_selected_row()
        if select_key is None:
            select_key = self._row_key(selected)
        had_focus = focus or (selected is not None and (selected.has_focus() or selected.is_focus()))
        items = self._items
        clear_box(self.list)
        if not items:
            self.stack.set_visible_child_name("empty")
            return
        now = int(time.time())
        target_row = parent_row = None
        parent_key = None
        if select_key and not select_key.endswith("/"):
            parent_key = (select_key.rsplit("/", 1)[0] if "/" in select_key else "") + "/"
        for entry in files_mod.md_rows(items, self._expanded_dirs()):
            if entry[0] == "dir":
                _, directory, members, expanded = entry
                fresh = not expanded and any((now - items[m].mtime) < files_mod.FRESH_SECS for m in members)
                label = directory or os.path.basename(self.project.path.rstrip("/")) or self.project.name or self.project.path
                row = MarkdownDirRow(directory, label, len(members), expanded, fresh)
                if parent_key == f"{directory}/":
                    parent_row = row
            else:
                row = MarkdownRow(items[entry[1]], now)
            self.list.append(row)
            if select_key is not None and self._row_key(row) == select_key:
                target_row = row
        self.stack.set_visible_child_name("list")
        # Fichier d'un dossier fermé : on garde son dossier sélectionné.
        target_row = target_row or parent_row
        if target_row is not None:
            self.list.select_row(target_row)
            if had_focus:
                target_row.grab_focus()

    def _set_expanded(self, directory: str, expanded: bool) -> None:
        dirs = self._expanded_dirs()
        if expanded:
            dirs.add(directory)
        else:
            dirs.discard(directory)
        self._render(select_key=f"{directory}/", focus=True)

    def _on_row_activated(self, _listbox, row) -> None:
        if isinstance(row, MarkdownDirRow):
            self._set_expanded(row.directory, not row.expanded)
        elif isinstance(row, MarkdownRow):
            self.window.open_preview(row.md.rel_path)

    def _on_key_pressed(self, _controller, keyval, _keycode, state) -> bool:
        mods = state & (Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SUPER_MASK)
        if mods or self.project is None:
            return False
        row = None
        widget = self.window.get_focus()
        while widget is not None and widget is not self.list:
            if isinstance(widget, (MarkdownRow, MarkdownDirRow)):
                row = widget
                break
            widget = widget.get_parent()
        if row is None:
            row = self.list.get_selected_row()
        # Flèches : ouvrir le dossier, le fermer, ou remonter d'un fichier à son dossier fermé.
        if keyval in (Gdk.KEY_Right, Gdk.KEY_Left):
            opening = keyval == Gdk.KEY_Right
            if isinstance(row, MarkdownDirRow) and row.expanded != opening:
                self._set_expanded(row.directory, opening)
                return True
            if isinstance(row, MarkdownRow) and not opening:
                self._set_expanded(row.md.directory, False)
                return True
            return False
        if keyval != Gdk.KEY_e:
            return False
        if isinstance(row, MarkdownRow):
            full_path = os.path.join(self.project.path, row.md.rel_path)
            self.window.open_in_editor(editor_mod.Target(file=full_path))
            return True
        return False
