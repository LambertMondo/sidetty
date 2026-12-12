"""Graphe des commits (branches, fusions, étiquettes) dans la barre latérale."""

import math

from gi.repository import Gdk, Gio, GObject, Gtk, Pango
import cairo

from ...git import display_ref
from ...git.graph import BOTTOM, MID, TOP, build_graph, visible_lanes
from ...i18n import tr
from ..logo import LogoArea
from ...util import clear_box, format_date, relative_time, run_async, safe_text

PAGE = 300
LANE_W = 11
PAD = 8
MAX_LANES = 14
COLORS = ["#3584e4", "#e66100", "#2ec27e", "#c061cb", "#e5a50a", "#f66151", "#33c7de", "#9a9996"]


def _rgb(hex_color):
    color = Gdk.RGBA()
    color.parse(hex_color)
    return color.red, color.green, color.blue


RGB = [_rgb(c) for c in COLORS]


class CommitItem(GObject.Object):
    __gtype_name__ = "SidettyCommitItem"

    def __init__(self, row):
        super().__init__()
        self.row = row


class GraphArea(Gtk.DrawingArea):
    __gtype_name__ = "SidettyGraphArea"

    def __init__(self, view):
        super().__init__()
        self.view = view
        self.graph_row = None
        self.set_content_height(24)
        self.set_draw_func(self._draw)

    def _draw(self, _area, cr, _width, height):
        row = self.graph_row
        if row is None:
            return
        mid = height / 2
        ys = {TOP: 0, MID: mid, BOTTOM: height}
        cr.set_line_width(1.6)
        cr.set_line_cap(cairo.LINE_CAP_ROUND)
        for c1, y1, c2, y2, color in row.segments:
            if c1 >= MAX_LANES or c2 >= MAX_LANES:
                continue
            x1, x2 = PAD + c1 * LANE_W, PAD + c2 * LANE_W
            ya, yb = ys[y1], ys[y2]
            cr.set_source_rgb(*RGB[color % len(RGB)])
            cr.move_to(x1, ya)
            if c1 == c2:
                cr.line_to(x2, yb)
            else:
                ym = (ya + yb) / 2
                cr.curve_to(x1, ym, x2, ym, x2, yb)
            cr.stroke()
        if row.col >= MAX_LANES:
            return
        x = PAD + row.col * LANE_W
        r, g, b = RGB[row.color % len(RGB)]
        cr.set_source_rgb(r, g, b)
        if row.commit.sha == self.view.head_oid:
            cr.arc(x, mid, 5.2, 0, 2 * math.pi)
            cr.set_line_width(2)
            cr.stroke()
            cr.arc(x, mid, 2.4, 0, 2 * math.pi)
            cr.fill()
        elif row.is_merge:
            cr.arc(x, mid, 4.2, 0, 2 * math.pi)
            cr.set_line_width(2)
            cr.stroke()
        else:
            cr.arc(x, mid, 3.6, 0, 2 * math.pi)
            cr.fill()


class GraphRowWidget(Gtk.Box):
    __gtype_name__ = "SidettyGraphRow"

    def __init__(self, view):
        super().__init__(spacing=4, margin_start=4)
        self.area = GraphArea(view)
        self.refs = Gtk.Box(spacing=3, valign=Gtk.Align.CENTER)
        self.subject = Gtk.Label(xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        self.meta = Gtk.Label(xalign=1)
        self.meta.add_css_class("dim-label")
        self.meta.add_css_class("caption")
        for widget in (self.area, self.refs, self.subject, self.meta):
            self.append(widget)


class GraphView(Gtk.Box):
    __gtype_name__ = "SidettyGraphView"

    def __init__(self, window):
        super().__init__(orientation=Gtk.Orientation.VERTICAL)
        self.window = window
        self.project = None
        self.head_oid = None
        self.limit = PAGE
        self.has_more = False
        self.loading = False
        self.lanes = 1
        self._token = None
        self._shas = []
        self._collapsed = False

        header = Gtk.Box(spacing=2)
        header.add_css_class("section-header")
        self.toggle_btn = Gtk.Button(hexpand=True)
        self.toggle_btn.add_css_class("flat")
        self.toggle_btn.add_css_class("card-header-toggle")
        toggle_box = Gtk.Box(spacing=4)
        self.chevron = Gtk.Label(label="▾")
        self.chevron.add_css_class("card-chevron")
        self.title_label = Gtk.Label(label=tr("GRAPHE"), xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        self.title_label.add_css_class("section-title")
        toggle_box.append(self.chevron)
        toggle_box.append(self.title_label)
        self.toggle_btn.set_child(toggle_box)
        self.toggle_btn.connect("clicked", lambda *_: window.toggle_card("graph"))

        self.all_toggle = Gtk.ToggleButton(icon_name="sidetty-branch-symbolic", tooltip_text=tr("Afficher toutes les branches"))
        self.all_toggle.add_css_class("flat")
        self.all_toggle.add_css_class("mini-button")
        self.all_toggle.set_active(bool(window.state.get("graph_all_branches", True)))
        self.all_toggle.connect("toggled", self._on_toggle_all)
        refresh = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Actualiser le graphe"))
        refresh.add_css_class("flat")
        refresh.add_css_class("mini-button")
        refresh.connect("clicked", lambda *_: self.reload(force=True))
        header.append(self.toggle_btn)
        header.append(self.all_toggle)
        header.append(refresh)

        self.store = Gio.ListStore(item_type=CommitItem)
        factory = Gtk.SignalListItemFactory()
        factory.connect("setup", self._on_setup)
        factory.connect("bind", self._on_bind)
        factory.connect("unbind", self._on_unbind)
        # Lignes affichées, pour ajuster la largeur du graphe aux couloirs visibles au défilement.
        self._bound = set()
        self._view_lanes = 1
        self.list = Gtk.ListView(model=Gtk.NoSelection(model=self.store), factory=factory)
        self.list.set_single_click_activate(True)
        self.list.add_css_class("graph-list")
        self.list.connect("activate", self._on_activate)

        self.scroller = Gtk.ScrolledWindow(vexpand=True, hscrollbar_policy=Gtk.PolicyType.NEVER)
        self.scroller.set_child(self.list)
        self.scroller.get_vadjustment().connect("value-changed", self._on_scrolled)
        self.scroller.get_vadjustment().connect("notify::page-size", lambda *_: self._update_visible_lanes())

        self.empty = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8, vexpand=True, margin_top=12)
        empty_label = Gtk.Label(label=tr("Aucun commit pour l'instant"))
        empty_label.add_css_class("dim-label")
        self.empty.append(empty_label)
        self.empty.append(LogoArea(size=30, faded=True))
        self.stack = Gtk.Stack(vexpand=True)
        self.stack.add_named(self.scroller, "list")
        self.stack.add_named(self.empty, "empty")

        self.append(header)
        self.append(self.stack)

    def set_collapsed(self, collapsed):
        self._collapsed = bool(collapsed)
        self.stack.set_visible(not self._collapsed)
        self.chevron.set_label("▸" if self._collapsed else "▾")
        self.title_label.set_label(tr("Graphe") if self._collapsed else tr("GRAPHE"))

    @property
    def all_branches(self):
        return self.all_toggle.get_active()

    def _on_toggle_all(self, *_args):
        self.window.state.set("graph_all_branches", self.all_branches)
        self.reload(force=True)

    def set_project(self, project):
        self.project = project
        self._token = None
        self.loading = False
        self.has_more = False
        self.head_oid = None
        self.limit = PAGE
        self._shas = []
        self.store.remove_all()
        if project is None or not project.repo.is_repo:
            self.stack.set_visible_child_name("empty")
            return
        self.reload(force=True)

    def reload(self, force=False, more=False):
        project = self.project
        if project is None or not project.repo.is_repo:
            return
        st = project.status
        key = (st.refs_sig if st else None, st.oid if st else None, st.upstream if st else None, self.all_branches)
        if not force and not more and key == project.graph_key:
            return
        project.graph_key = key
        self.head_oid = st.oid if st else None
        token = object()
        self._token = token
        self.loading = True
        limit, all_branches = self.limit, self.all_branches
        repo = project.repo

        def work():
            commits = repo.log(limit, all_branches=all_branches)
            rows, lanes = build_graph(commits)
            return rows, lanes, len(commits)

        def done(result, error):
            if self._token is not token:
                return
            self.loading = False
            if error is not None:
                self.window.show_error(tr("Graphe git"), str(error))
                return
            rows, lanes, count = result
            self.has_more = count >= limit
            lanes = min(max(lanes, 1), MAX_LANES)
            shas = [r.commit.sha for r in rows]
            old_n = len(self._shas)
            if more and lanes == self.lanes and shas[:old_n] == self._shas:
                self.store.splice(old_n, 0, [CommitItem(r) for r in rows[old_n:]])
            else:
                self.lanes = lanes
                self.store.splice(0, self.store.get_n_items(), [CommitItem(r) for r in rows])
            self._shas = shas
            self.stack.set_visible_child_name("list" if rows else "empty")
            self._update_visible_lanes()

        run_async(work, done)

    def _update_visible_lanes(self):
        """Largeur des couloirs selon les seules lignes visibles (pas tout l'historique chargé)."""
        n = self.store.get_n_items()
        adj = self.scroller.get_vadjustment()
        if n == 0 or adj.get_upper() <= 0:
            lanes = 1
        else:
            row_h = adj.get_upper() / n
            first = max(0, int(adj.get_value() / row_h))
            last = min(n, int((adj.get_value() + adj.get_page_size()) / row_h) + 1)
            rows = [self.store.get_item(i).row for i in range(first, max(first + 1, last))]
            lanes = visible_lanes(rows)
        lanes = min(max(lanes, 1), MAX_LANES)
        if lanes == self._view_lanes:
            return
        self._view_lanes = lanes
        for widget in self._bound:
            widget.area.set_content_width(PAD * 2 + (lanes - 1) * LANE_W)

    def _on_scrolled(self, adj):
        self._update_visible_lanes()
        if self.has_more and not self.loading and adj.get_value() + adj.get_page_size() >= adj.get_upper() - 300:
            self.limit += PAGE
            self.reload(more=True)

    def _on_setup(self, _factory, item):
        item.set_child(GraphRowWidget(self))

    def _on_bind(self, _factory, item):
        widget = item.get_child()
        row = item.get_item().row
        commit = row.commit
        widget.area.graph_row = row
        widget.area.set_content_width(PAD * 2 + (self._view_lanes - 1) * LANE_W)
        self._bound.add(widget)
        widget.area.queue_draw()

        clear_box(widget.refs)
        refs = commit.refs
        for kind, name in refs[:2]:
            badge = Gtk.Label(label=display_ref(name), ellipsize=Pango.EllipsizeMode.END, max_width_chars=16)
            badge.add_css_class("ref-badge")
            badge.add_css_class(f"ref-{kind}")
            widget.refs.append(badge)
        if len(refs) > 2:
            more = Gtk.Label(label=f"+{len(refs) - 2}")
            more.add_css_class("ref-badge")
            widget.refs.append(more)
        widget.refs.set_visible(bool(refs))

        subject = safe_text(commit.subject)
        widget.subject.set_label(subject)
        widget.meta.set_label(relative_time(commit.date, short=True))
        refs_text = ", ".join(safe_text(n) for _k, n in refs)
        widget.set_tooltip_text(
            f"{subject}\n{safe_text(commit.author)} — {format_date(commit.date)}\n{commit.sha[:10]}"
            + (f"\n{refs_text}" if refs_text else "")
        )

    def _on_unbind(self, _factory, item):
        self._bound.discard(item.get_child())

    def _on_activate(self, _list, position):
        item = self.store.get_item(position)
        if item is None or self.project is None:
            return
        self.window.open_commit(item.row.commit)
