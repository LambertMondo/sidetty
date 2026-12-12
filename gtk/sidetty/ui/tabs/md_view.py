"""Colonne d'aperçu GTK : rendu Markdown du modèle commun et affichage texte brut."""

from __future__ import annotations

import os

from gi.repository import Gdk, GLib, Gtk, Pango

from ...files import editor as editor_mod
from ... import files as files_mod
from ...text import highlight as highlight_mod
from ...text import markdown as md_mod
from ...i18n import tr
from ...util import run_async, safe_text

RELOAD_INTERVAL_SECS = 1
BULLETS = ("•", "◦", "▪")


# Largeur d'affichage et coupe des tableaux : fonctions pures dans `markdown.py` (testées sans GTK).
_display_width = md_mod.display_width
table_column_widths = md_mod.table_column_widths
wrap_segments = md_mod.wrap_segments


def _cell_plain_segments(inlines: list[dict]) -> list[tuple[str, list[str]]]:
    """Transforme les inlines d'une cellule en segments `(texte, [tags])` sans saut de ligne."""
    segs: list[tuple[str, list[str]]] = []
    i = 0
    n = len(inlines)
    while i < n:
        cur = inlines[i]
        if "image" in cur:
            alt = cur.get("text", "").replace("\n", " ")
            url = cur.get("image", "")
            if alt:
                segs.append(("▣ ", ["accent"]))
                segs.append((alt, ["italic"]))
            else:
                segs.append(("▣", ["accent"]))
            if url:
                segs.append((f" ({url})", ["dim"]))
            i += 1
            continue
        if "link" in cur:
            url = cur["link"]
            j = i
            link_text = []
            while j < n and inlines[j].get("link") == url and "image" not in inlines[j]:
                item = inlines[j]
                t = item.get("text", "").replace("\n", " ").replace("\t", "    ")
                link_text.append(t)
                segs.append((t, _inline_tags(item)))
                j += 1
            joined = "".join(link_text).strip()
            if url and joined != url and f"mailto:{joined}" != url:
                segs.append((f" ({url})", ["dim"]))
            i = j
            continue
        t = cur.get("text", "").replace("\n", " ").replace("\t", "    ")
        segs.append((t, _inline_tags(cur)))
        i += 1
    return segs


def markdown_columns(view: Gtk.TextView) -> int | None:
    """Nombre de colonnes à chasse fixe visibles dans `view` (pour couper les tableaux), ou
    `None` tant que la vue n'a pas de taille."""
    width = view.get_width() - view.get_left_margin() - view.get_right_margin()
    if width <= 0:
        return None
    layout = view.create_pango_layout("M" * 20)
    layout.set_font_description(Pango.FontDescription.from_string("monospace"))
    char_px = layout.get_pixel_size()[0] / 20
    if char_px <= 0:
        return None
    # Une colonne de marge : l'estimation de la police ne doit pas faire déborder le tableau.
    return max(10, int(width / char_px) - 1)


def _inline_tags(item: dict) -> list[str]:
    tags: list[str] = []
    if item.get("bold"):
        tags.append("bold")
    if item.get("italic"):
        tags.append("italic")
    if item.get("strike"):
        tags.append("strike")
    if item.get("code"):
        tags.append("inline-code")
    elif "link" in item:
        tags.append("link")
    return tags


def install_markdown_tags(buf: Gtk.TextBuffer) -> None:
    """Crée sur `buf` les balises de mise en forme utilisées par le rendu Markdown."""
    table = buf.get_tag_table()
    specs = {
        "h1": {"weight": Pango.Weight.BOLD, "scale": 1.6, "pixels-above-lines": 4, "pixels-below-lines": 4},
        "h2": {"weight": Pango.Weight.BOLD, "scale": 1.35, "pixels-above-lines": 4, "pixels-below-lines": 2},
        "h3": {"weight": Pango.Weight.BOLD, "scale": 1.15, "pixels-above-lines": 2},
        "h4": {"weight": Pango.Weight.BOLD, "scale": 1.0},
        "h5": {"weight": Pango.Weight.BOLD, "scale": 1.0},
        "h6": {"weight": Pango.Weight.BOLD, "scale": 1.0},
        "bold": {"weight": Pango.Weight.BOLD},
        "italic": {"style": Pango.Style.ITALIC},
        "strike": {"strikethrough": True},
        "mono": {"family": "monospace"},
        "inline-code": {"family": "monospace"},
        "code-block": {"family": "monospace", "left-margin": 8, "right-margin": 8},
        "table-line": {"family": "monospace", "wrap-mode": Gtk.WrapMode.NONE},
        "link": {"underline": Pango.Underline.SINGLE},
        "accent": {},
        "dim": {},
        "quote-bar": {},
        "quote-text": {},
        "check-done": {},
        "rule-line": {"size-points": 2, "pixels-above-lines": 6, "pixels-below-lines": 6},
        "target-line": {},
        "error": {},
    }
    for name, props in specs.items():
        if table.lookup(name) is not None:
            continue
        tag = Gtk.TextTag(name=name)
        for key, value in props.items():
            tag.set_property(key, value)
        table.add(tag)


def apply_markdown_theme(buf: Gtk.TextBuffer, dark: bool) -> None:
    """Adapte les couleurs des balises Markdown de `buf` au thème clair ou sombre actif."""
    table = buf.get_tag_table()
    if dark:
        accent = "#62a0ea"
        dim = "#9a9996"
        quote = "#c0bfbc"
        code_fg = "#f8e45c"
        inline_bg = "rgba(255,255,255,0.10)"
        block_bg = "rgba(255,255,255,0.06)"
        rule_bg = "rgba(255,255,255,0.22)"
        target_bg = "rgba(98,160,234,0.20)"
        green = "#57e389"
        red = "#f66151"
    else:
        accent = "#1c71d8"
        dim = "#5e5c64"
        quote = "#4a4850"
        code_fg = "#986a44"
        inline_bg = "rgba(0,0,0,0.07)"
        block_bg = "rgba(0,0,0,0.05)"
        rule_bg = "rgba(0,0,0,0.20)"
        target_bg = "rgba(28,113,216,0.12)"
        green = "#26a269"
        red = "#c01c28"

    updates = {
        "h1": {"foreground": accent},
        "h2": {"foreground": accent},
        "h3": {"foreground": accent},
        "link": {"foreground": accent},
        "accent": {"foreground": accent},
        "dim": {"foreground": dim},
        "quote-bar": {"foreground": accent},
        "quote-text": {"foreground": quote},
        "inline-code": {"foreground": code_fg, "background": inline_bg},
        "code-block": {"paragraph-background": block_bg},
        "rule-line": {"paragraph-background": rule_bg},
        "target-line": {"paragraph-background": target_bg},
        "check-done": {"foreground": green},
        "error": {"foreground": red},
    }
    for name, props in updates.items():
        tag = table.lookup(name)
        if tag is not None:
            for key, value in props.items():
                tag.set_property(key, value)


def render_markdown_to_buffer(
    buf: Gtk.TextBuffer, blocks: list[dict], *, append: bool = False, columns: int | None = None
) -> None:
    """Remplit (ou complète si `append=True`) `buf` avec le rendu Markdown du modèle commun.
    `columns` : largeur visible en colonnes ; le texte des cellules de tableau y passe à la ligne."""
    if not append:
        buf.set_text("")
    start_offset = buf.get_end_iter().get_offset()

    def insert_styled(text: str, tags: list[str]) -> None:
        if not text:
            return
        end = buf.get_end_iter()
        start_off = end.get_offset()
        buf.insert(end, text)
        if tags:
            start_it = buf.get_iter_at_offset(start_off)
            end_it = buf.get_end_iter()
            for tag_name in tags:
                buf.apply_tag_by_name(tag_name, start_it, end_it)

    def insert_inlines(inlines: list[dict], extra_tags: list[str]) -> None:
        i = 0
        n = len(inlines)
        while i < n:
            cur = inlines[i]
            if "image" in cur:
                alt = cur.get("text", "")
                url = cur.get("image", "")
                if alt:
                    insert_styled("▣ ", extra_tags + ["accent"])
                    insert_styled(alt, extra_tags + ["italic"])
                else:
                    insert_styled("▣", extra_tags + ["accent"])
                if url:
                    insert_styled(f" ({url})", extra_tags + ["dim"])
                i += 1
                continue
            if "link" in cur:
                url = cur["link"]
                j = i
                link_text = []
                while j < n and inlines[j].get("link") == url and "image" not in inlines[j]:
                    item = inlines[j]
                    t = item.get("text", "")
                    link_text.append(t)
                    insert_styled(t, extra_tags + _inline_tags(item))
                    j += 1
                joined = "".join(link_text).strip()
                if url and joined != url and f"mailto:{joined}" != url:
                    insert_styled(f" ({url})", extra_tags + ["dim"])
                i = j
                continue
            insert_styled(cur.get("text", ""), extra_tags + _inline_tags(cur))
            i += 1

    def ensure_margin_tag(left_px: int, hanging_px: int = 0) -> str:
        name = f"indent-{left_px}-{hanging_px}"
        table = buf.get_tag_table()
        if table.lookup(name) is None:
            tag = Gtk.TextTag(name=name)
            tag.set_property("left-margin", left_px)
            if hanging_px:
                tag.set_property("indent", -hanging_px)
            table.add(tag)
        return name

    def emit_table(block: dict, extra_tags: list[str], quote_prefix: str) -> None:
        aligns = block.get("align", [])
        head = block.get("head", [])
        rows = block.get("rows", [])
        ncols = max(len(aligns), len(head))
        if ncols == 0:
            return
        head_segs = [_cell_plain_segments(head[c]) if c < len(head) else [] for c in range(ncols)]
        body_segs = [[_cell_plain_segments(r[c]) if c < len(r) else [] for c in range(ncols)] for r in rows]

        def segs_width(segs):
            return sum(_display_width(t) for t, _ in segs)

        natural = [max([1, segs_width(head_segs[c])] + [segs_width(r[c]) for r in body_segs]) for c in range(ncols)]
        avail = columns - _display_width(quote_prefix) if columns else None
        col_w = table_column_widths(natural, avail)

        def emit_row(cells, is_head: bool) -> None:
            # Le texte trop long d'une cellule passe à la ligne dans sa colonne ; la rangée prend
            # la hauteur de sa cellule la plus haute.
            wrapped = [wrap_segments(cells[c], col_w[c]) for c in range(ncols)]
            for i in range(max(len(w) for w in wrapped)):
                emit_line([w[i] if i < len(w) else [] for w in wrapped], is_head)

        def emit_line(cells, is_head: bool) -> None:
            line_start = buf.get_end_iter().get_offset()
            if quote_prefix:
                insert_styled(quote_prefix, ["quote-bar"])
            for c in range(ncols):
                if c > 0:
                    insert_styled(" │ ", ["table-line", "dim"])
                segs = cells[c]
                w = segs_width(segs)
                pad = max(0, col_w[c] - w)
                al = aligns[c] if c < len(aligns) else "none"
                cell_extra = ["table-line", "bold"] if is_head else ["table-line"]
                if al == "right":
                    if pad:
                        insert_styled(" " * pad, ["table-line"])
                    for t, ts in segs:
                        insert_styled(t, cell_extra + ts)
                elif al == "center":
                    left_p = pad // 2
                    right_p = pad - left_p
                    if left_p:
                        insert_styled(" " * left_p, ["table-line"])
                    for t, ts in segs:
                        insert_styled(t, cell_extra + ts)
                    if right_p:
                        insert_styled(" " * right_p, ["table-line"])
                else:
                    for t, ts in segs:
                        insert_styled(t, cell_extra + ts)
                    if pad:
                        insert_styled(" " * pad, ["table-line"])
            insert_styled("\n", ["table-line"])
            s_it = buf.get_iter_at_offset(line_start)
            e_it = buf.get_end_iter()
            for t in extra_tags:
                buf.apply_tag_by_name(t, s_it, e_it)

        emit_row(head_segs, True)
        sep_str = "─┼─".join("─" * w for w in col_w)
        line_start = buf.get_end_iter().get_offset()
        if quote_prefix:
            insert_styled(quote_prefix, ["quote-bar"])
        insert_styled(sep_str + "\n", ["table-line", "dim"])
        s_it = buf.get_iter_at_offset(line_start)
        e_it = buf.get_end_iter()
        for t in extra_tags:
            buf.apply_tag_by_name(t, s_it, e_it)
        for r in body_segs:
            emit_row(r, False)

    def emit_code(lang: str, text: str, extra_tags: list[str], quote_prefix: str, dim_code: bool = False) -> None:
        code_tags = ["code-block", "dim"] if dim_code else ["code-block"]
        if lang:
            line_start = buf.get_end_iter().get_offset()
            if quote_prefix:
                insert_styled(quote_prefix, ["quote-bar"])
            insert_styled(f"  {lang}\n", ["code-block", "dim"])
            s_it = buf.get_iter_at_offset(line_start)
            for t in extra_tags:
                buf.apply_tag_by_name(t, s_it, buf.get_end_iter())
        for raw_line in text.split("\n"):
            line_start = buf.get_end_iter().get_offset()
            if quote_prefix:
                insert_styled(quote_prefix, ["quote-bar"])
            expanded = raw_line.replace("\t", "    ")
            insert_styled(f"  {expanded}\n", code_tags)
            s_it = buf.get_iter_at_offset(line_start)
            for t in extra_tags:
                buf.apply_tag_by_name(t, s_it, buf.get_end_iter())

    def emit_blocks(
        block_list: list[dict],
        *,
        list_depth: int = 0,
        margin_px: int = 0,
        quote_prefix: str = "",
        extra_tags: list[str] | None = None,
        tight_parent: bool = False,
        first_prefix: tuple[str, list[str], int] | None = None,
    ) -> None:
        base_tags = list(extra_tags or [])
        emitted_any = False

        for block in block_list:
            if emitted_any and not tight_parent:
                if quote_prefix:
                    insert_styled(quote_prefix + "\n", ["quote-bar"])
                else:
                    insert_styled("\n", [])
            emitted_any = True

            kind = block["type"]
            m_tag = [ensure_margin_tag(margin_px)] if margin_px > 0 else []

            if kind == "heading":
                level = block.get("level", 1)
                htag = f"h{min(max(level, 1), 6)}"
                line_start = buf.get_end_iter().get_offset()
                if quote_prefix:
                    insert_styled(quote_prefix, ["quote-bar"])
                insert_inlines(block.get("inlines", []), base_tags + [htag])
                insert_styled("\n", [htag])
                s_it = buf.get_iter_at_offset(line_start)
                for t in m_tag:
                    buf.apply_tag_by_name(t, s_it, buf.get_end_iter())
            elif kind == "paragraph":
                line_start = buf.get_end_iter().get_offset()
                if quote_prefix:
                    insert_styled(quote_prefix, ["quote-bar"])
                hanging = 0
                if first_prefix is not None:
                    ptext, ptags, hanging = first_prefix
                    first_prefix = None
                    insert_styled(ptext, ptags)
                insert_inlines(block.get("inlines", []), base_tags)
                insert_styled("\n", base_tags)
                s_it = buf.get_iter_at_offset(line_start)
                if hanging > 0 or margin_px > 0:
                    buf.apply_tag_by_name(ensure_margin_tag(margin_px, hanging), s_it, buf.get_end_iter())
            elif kind == "code":
                if first_prefix is not None:
                    ptext, ptags, _ = first_prefix
                    first_prefix = None
                    insert_styled(ptext + "\n", ptags + m_tag)
                emit_code(block.get("lang", ""), block.get("text", ""), m_tag, quote_prefix)
            elif kind == "frontmatter":
                emit_code("yaml", block.get("text", ""), m_tag, quote_prefix, dim_code=True)
            elif kind == "quote":
                emit_blocks(
                    block.get("blocks", []),
                    list_depth=list_depth,
                    margin_px=margin_px + 8,
                    quote_prefix=quote_prefix + "▎ ",
                    extra_tags=base_tags + ["quote-text"],
                    tight_parent=False,
                )
            elif kind == "list":
                ordered = block.get("ordered", False)
                start_num = block.get("start", 1)
                tight = block.get("tight", True)
                items = block.get("items", [])
                max_w = len(str(start_num + max(0, len(items) - 1)))
                for idx, item in enumerate(items):
                    if idx > 0 and not tight:
                        if quote_prefix:
                            insert_styled(quote_prefix + "\n", ["quote-bar"])
                        else:
                            insert_styled("\n", [])
                    if ordered:
                        marker = f"{start_num + idx:>{max_w}}. "
                    else:
                        marker = f"{BULLETS[list_depth % len(BULLETS)]} "
                    checked = item.get("checked")
                    item_tags = list(base_tags)
                    if checked is True:
                        prefix_str = marker + "[✓] "
                        prefix_tags = ["check-done"]
                        item_tags.append("dim")
                    elif checked is False:
                        prefix_str = marker + "[ ] "
                        prefix_tags = ["accent"]
                    else:
                        prefix_str = marker
                        prefix_tags = ["accent"]
                    hanging_px = max(16, len(prefix_str) * 8)
                    child_margin = margin_px + hanging_px
                    item_blocks = item.get("blocks", [])
                    if not item_blocks:
                        line_start = buf.get_end_iter().get_offset()
                        if quote_prefix:
                            insert_styled(quote_prefix, ["quote-bar"])
                        insert_styled(prefix_str + "\n", prefix_tags)
                        buf.apply_tag_by_name(
                            ensure_margin_tag(child_margin, hanging_px),
                            buf.get_iter_at_offset(line_start),
                            buf.get_end_iter(),
                        )
                    else:
                        emit_blocks(
                            item_blocks,
                            list_depth=list_depth + 1,
                            margin_px=child_margin,
                            quote_prefix=quote_prefix,
                            extra_tags=item_tags,
                            tight_parent=tight,
                            first_prefix=(prefix_str, prefix_tags, hanging_px),
                        )
            elif kind == "rule":
                line_start = buf.get_end_iter().get_offset()
                if quote_prefix:
                    insert_styled(quote_prefix, ["quote-bar"])
                insert_styled(" \n", ["rule-line"])
                s_it = buf.get_iter_at_offset(line_start)
                for t in m_tag:
                    buf.apply_tag_by_name(t, s_it, buf.get_end_iter())
            elif kind == "table":
                emit_table(block, m_tag, quote_prefix)
            elif kind == "html":
                for raw_line in block.get("text", "").split("\n"):
                    line_start = buf.get_end_iter().get_offset()
                    if quote_prefix:
                        insert_styled(quote_prefix, ["quote-bar"])
                    insert_styled(raw_line.replace("\t", "    ") + "\n", ["dim", "mono"])
                    s_it = buf.get_iter_at_offset(line_start)
                    for t in m_tag:
                        buf.apply_tag_by_name(t, s_it, buf.get_end_iter())

    emit_blocks(blocks)
    # Retire le dernier saut de ligne ajouté par ce rendu pour ne pas laisser de ligne vide.
    end = buf.get_end_iter()
    if end.get_offset() > start_offset:
        prev = buf.get_iter_at_offset(end.get_offset() - 1)
        if buf.get_text(prev, end, False) == "\n":
            buf.delete(prev, end)


class PreviewPanel(Gtk.Box):
    """Colonne d'aperçu à droite de la zone principale (Markdown ou texte brut)."""

    __gtype_name__ = "SidettyPreviewPanel"

    def __init__(self, window):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, visible=False)
        self.window = window
        self.project = None
        self._rel_path: str | None = None
        self._full_path: str | None = None
        self._stamp: tuple[int, int] | None = None
        self._deleted = False
        self._inflight = False
        self._token = None
        self._is_markdown = False
        self._is_plain_text = False
        self._last_blocks: list[dict] | None = None
        self._target_line: int | None = None
        self._scroll_to_target = False

        self.set_size_request(240, -1)
        self.add_css_class("preview-panel")

        # En-tête d'une ligne : chemin relatif tronqué par le début + (supprimé) + ×.
        header = Gtk.Box(spacing=6)
        header.add_css_class("diff-toolbar")
        self.path_label = Gtk.Label(xalign=0, hexpand=True, ellipsize=Pango.EllipsizeMode.START)
        self.path_label.add_css_class("caption")
        self.path_label.add_css_class("heading")
        self.deleted_label = Gtk.Label(label=tr("(supprimé)"), visible=False)
        self.deleted_label.add_css_class("caption")
        self.deleted_label.add_css_class("status-M")
        close_btn = Gtk.Button(label="×", tooltip_text=tr("Fermer"), valign=Gtk.Align.CENTER)
        close_btn.add_css_class("flat")
        close_btn.add_css_class("mini-button")
        close_btn.connect("clicked", lambda *_: self.close_preview())
        # Bouton « ouvrir dans l'éditeur » : visible pour qu'on n'ait pas à deviner la touche `e`.
        self.edit_btn = Gtk.Button(label=tr("✎ éditeur (e)"), tooltip_text=tr("Éditeur : ouvrir le fichier affiché"), valign=Gtk.Align.CENTER)
        self.edit_btn.add_css_class("flat")
        self.edit_btn.add_css_class("mini-button")
        self.edit_btn.set_action_name("win.editor-open-viewed")
        header.append(self.path_label)
        header.append(self.deleted_label)
        header.append(self.edit_btn)
        header.append(close_btn)

        self.buffer = Gtk.TextBuffer()
        self._install_tags()
        self._highlight_tags = {}

        self.view = Gtk.TextView(
            buffer=self.buffer,
            editable=False,
            cursor_visible=False,
            wrap_mode=Gtk.WrapMode.WORD_CHAR,
            top_margin=10,
            bottom_margin=24,
            left_margin=14,
            right_margin=14,
        )
        self.view.add_css_class("diff-view")
        self.view.add_css_class("preview-view")

        keys = Gtk.EventControllerKey()
        keys.connect("key-pressed", self._on_key_pressed)
        self.view.add_controller(keys)

        self.scroller = Gtk.ScrolledWindow(hexpand=True, vexpand=True)
        self.scroller.set_child(self.view)
        # Largeur changée : les tableaux Markdown sont recoupés à la nouvelle largeur.
        self._md_columns = None
        self._md_relayout_id = 0
        self.scroller.get_hadjustment().connect("notify::page-size", self._on_width_changed)

        self.append(header)
        self.append(self.scroller)

        self.apply_theme(window.is_dark())
        GLib.timeout_add_seconds(RELOAD_INTERVAL_SECS, self._on_reload_tick)

    def _install_tags(self) -> None:
        install_markdown_tags(self.buffer)

    def apply_theme(self, dark: bool) -> None:
        """Adapte les couleurs des tags au thème clair ou sombre actif."""
        apply_markdown_theme(self.buffer, dark)
        for index, tag in self._highlight_tags.items():
            tag.set_property("foreground", self._highlight_color(index))

    def _highlight_color(self, index: int) -> str:
        """Couleur d'un indice de la palette du thème ; `highlight.DIM` : texte atténué (mélange
        du texte et du fond, comme le rendu « atténué » d'un terminal)."""
        colors = self.window.terminal_colors()
        if index != highlight_mod.DIM:
            return colors["palette"][index]
        fg = Gdk.RGBA()
        bg = Gdk.RGBA()
        if not (fg.parse(colors["foreground"]) and bg.parse(colors["background"])):
            return colors["foreground"]
        mix = [round(255 * (0.6 * a + 0.4 * b)) for a, b in ((fg.red, bg.red), (fg.green, bg.green), (fg.blue, bg.blue))]
        return "#{:02x}{:02x}{:02x}".format(*mix)

    def _highlight_tag(self, index: int) -> Gtk.TextTag:
        """Tag de coloration pour un indice de la palette du thème (créé à la première demande)."""
        tag = self._highlight_tags.get(index)
        if tag is None:
            name = "hl-dim" if index == highlight_mod.DIM else f"hl-{index}"
            tag = self.buffer.create_tag(name, foreground=self._highlight_color(index))
            self._highlight_tags[index] = tag
        return tag

    # -- gestion par projet -------------------------------------------------- #

    def _save_scroll(self) -> None:
        if self.project is not None and self.get_visible():
            self.project.viewer_scroll = self.scroller.get_vadjustment().get_value()

    def set_project(self, project) -> None:
        self._save_scroll()
        self.project = project
        self._target_line = None
        self._scroll_to_target = False
        if project is None or not project.viewer_path:
            self._rel_path = None
            self._full_path = None
            self._stamp = None
            self._deleted = False
            self._inflight = False
            self._token = None
            self._is_markdown = False
            self._is_plain_text = False
            self.set_visible(False)
            return
        self._open_internal(project.viewer_path, restore_scroll=project.viewer_scroll)

    def open_file(self, rel_path: str, line: int | None = None) -> None:
        if self.project is None:
            return
        target = line if (line is not None and line > 0) else None
        same = self.project.viewer_path == rel_path and self.get_visible()
        if same:
            if target is not None:
                self._target_line = target
                self._scroll_to_target = True
                scroll: float | None = None
            else:
                self._target_line = None
                self._scroll_to_target = False
                scroll = self.scroller.get_vadjustment().get_value()
        else:
            self.project.viewer_path = rel_path
            self.project.viewer_scroll = 0.0
            self._target_line = target
            self._scroll_to_target = target is not None
            scroll = 0.0
        self._open_internal(rel_path, restore_scroll=scroll)

    def _open_internal(self, rel_path: str, restore_scroll: float | None = 0.0) -> None:
        if self.project is None:
            return
        was_visible = self.get_visible()
        self._rel_path = rel_path
        self._full_path = os.path.join(self.project.path, rel_path)
        self._deleted = False
        safe_rel = safe_text(rel_path)
        self.path_label.set_label(safe_rel)
        self.path_label.set_tooltip_text(safe_rel)
        self.deleted_label.set_visible(False)
        self.edit_btn.set_visible(True)
        self.set_visible(True)
        if not was_visible:
            self.window.on_preview_shown()
        self._load(preserve_scroll=restore_scroll, keep_bottom=False)

    def close_preview(self) -> None:
        if self.project is not None:
            self.project.viewer_path = None
            self.project.viewer_scroll = 0.0
        self._rel_path = None
        self._full_path = None
        self._stamp = None
        self._deleted = False
        self._inflight = False
        self._token = None
        self._target_line = None
        self._scroll_to_target = False
        self._is_markdown = False
        self._is_plain_text = False
        self.set_visible(False)
        self.window.on_preview_closed()

    def focus_view(self) -> None:
        self.view.grab_focus()

    def has_preview_focus(self) -> bool:
        focus = self.window.get_focus()
        return focus is not None and (focus is self or focus.is_ancestor(self))

    def editor_target(self) -> editor_mod.Target | None:
        """Cible à ouvrir dans l'éditeur : ligne ciblée si visible, sinon première ligne visible
        (texte brut) ; pour du Markdown rendu, la ligne ciblée seulement (comme `viewer_line` côté TUI)."""
        if not self.get_visible() or not self._full_path:
            return None
        line = self._visible_line() if self._is_plain_text else self._target_line
        return editor_mod.Target(file=self._full_path, line=line)

    def _visible_line(self) -> int | None:
        rect = self.view.get_visible_rect()
        if self._target_line is not None and self._target_line >= 1:
            ok, it = self.buffer.get_iter_at_line(self._target_line - 1)
            if ok:
                y, h = self.view.get_line_yrange(it)
                if rect.height <= 0 or (y + h > rect.y and y < rect.y + rect.height):
                    return self._target_line
        res = self.view.get_line_at_y(rect.y)
        it = res[0] if isinstance(res, tuple) else res
        return it.get_line() + 1

    def _on_key_pressed(self, _controller, keyval, _keycode, state) -> bool:
        mods = state & (Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SUPER_MASK)
        if mods:
            return False
        if keyval == Gdk.KEY_e:
            self.window.open_viewer_in_editor()
            return True
        if keyval in (Gdk.KEY_Escape, Gdk.KEY_q):
            self.close_preview()
            return True
        # Mêmes touches de défilement que dans la version terminal.
        adj = self.scroller.get_vadjustment()
        bottom = max(0.0, adj.get_upper() - adj.get_page_size())
        line = adj.get_step_increment() or 20.0
        page = max(line, adj.get_page_size() - 2 * line)
        targets = {
            Gdk.KEY_Down: adj.get_value() + line,
            Gdk.KEY_j: adj.get_value() + line,
            Gdk.KEY_Up: adj.get_value() - line,
            Gdk.KEY_k: adj.get_value() - line,
            Gdk.KEY_Page_Down: adj.get_value() + page,
            Gdk.KEY_space: adj.get_value() + page,
            Gdk.KEY_Page_Up: adj.get_value() - page,
            Gdk.KEY_Home: 0.0,
            Gdk.KEY_g: 0.0,
            Gdk.KEY_End: bottom,
            Gdk.KEY_G: bottom,
        }
        if keyval in targets:
            adj.set_value(min(max(0.0, targets[keyval]), bottom))
            return True
        return False

    # -- chargement asynchrone et rechargement automatique ------------------- #

    def _load(self, preserve_scroll: float | None = None, keep_bottom: bool = False) -> None:
        full_path = self._full_path
        if not full_path:
            return
        token = object()
        self._token = token
        self._inflight = True

        highlight_on = bool(self.window.settings.get("syntax_highlight", True))

        def work():
            stamp = files_mod.file_stamp(full_path)
            data = files_mod.read_preview(full_path)
            blocks = md_mod.parse(data.text) if data.kind == "text" and data.is_markdown else None
            # Coloration calculée ici, hors du fil de l'interface (même texte que celui affiché).
            spans = None
            if highlight_on and data.kind == "text" and not data.is_markdown:
                spans = highlight_mod.spans(data.text.replace("\t", "    "), full_path)
            return data, blocks, stamp, spans

        def done(result, error):
            if self._token is not token:
                return
            self._inflight = False
            if error is not None or result is None:
                return
            data, blocks, stamp, spans = result
            self._stamp = stamp
            self._deleted = False
            self.deleted_label.set_visible(False)
            self.edit_btn.set_visible(True)
            self._render_data(data, blocks, spans)
            if self._scroll_to_target:
                self._scroll_to_target = False
                target = self._target_line
                if data.kind == "text" and not data.is_markdown and target is not None:
                    line_count = data.text.count("\n") + (0 if not data.text or data.text.endswith("\n") else 1)
                    if 1 <= target <= line_count:
                        GLib.idle_add(self._scroll_to_line, target, token)
                    else:
                        GLib.idle_add(self._scroll_to_bottom, token)
                elif preserve_scroll is not None:
                    GLib.idle_add(self._restore_scroll_pos, preserve_scroll, token)
                else:
                    GLib.idle_add(self._restore_scroll_pos, 0.0, token)
            elif keep_bottom:
                GLib.idle_add(self._scroll_to_bottom, token)
            elif preserve_scroll is not None:
                GLib.idle_add(self._restore_scroll_pos, preserve_scroll, token)

        run_async(work, done)

    def _render_data(self, data: files_mod.PreviewData, blocks: list[dict] | None, spans=None) -> None:
        if data.kind == "text":
            self._is_markdown = data.is_markdown
            self._is_plain_text = not data.is_markdown
            if data.is_markdown and blocks is not None:
                self._last_blocks = blocks
                self.view.set_monospace(False)
                self._md_columns = markdown_columns(self.view)
                render_markdown_to_buffer(self.buffer, blocks, columns=self._md_columns)
            else:
                self._last_blocks = None
                self.view.set_monospace(True)
                self.buffer.set_text(data.text.replace("\t", "    "))
                for start, end, index in spans or ():
                    self.buffer.apply_tag(
                        self._highlight_tag(index),
                        self.buffer.get_iter_at_offset(start),
                        self.buffer.get_iter_at_offset(end),
                    )
                target = self._target_line
                line_count = data.text.count("\n") + (0 if not data.text or data.text.endswith("\n") else 1)
                if target is not None and 1 <= target <= line_count:
                    ok, start_it = self.buffer.get_iter_at_line(target - 1)
                    if ok:
                        end_it = start_it.copy()
                        if not end_it.ends_line():
                            end_it.forward_to_line_end()
                        if not end_it.is_end():
                            end_it.forward_char()
                        self.buffer.apply_tag_by_name("target-line", start_it, end_it)
        elif data.kind in ("too_large", "binary"):
            self._is_markdown = False
            self._is_plain_text = False
            self._last_blocks = None
            self.view.set_monospace(False)
            self.buffer.set_text(data.message)
            self.buffer.apply_tag_by_name("dim", self.buffer.get_start_iter(), self.buffer.get_end_iter())
        else:
            self._is_markdown = False
            self._is_plain_text = False
            self._last_blocks = None
            self.edit_btn.set_visible(False)
            self.view.set_monospace(False)
            self.buffer.set_text(data.message)
            self.buffer.apply_tag_by_name("error", self.buffer.get_start_iter(), self.buffer.get_end_iter())

    def _on_width_changed(self, *_args) -> None:
        if self._md_relayout_id:
            GLib.source_remove(self._md_relayout_id)
        self._md_relayout_id = GLib.timeout_add(120, self._relayout_markdown)

    def _relayout_markdown(self) -> bool:
        self._md_relayout_id = 0
        if not self._is_markdown or self._last_blocks is None:
            return False
        columns = markdown_columns(self.view)
        if columns == self._md_columns:
            return False
        self._md_columns = columns
        vadj = self.scroller.get_vadjustment()
        ratio = vadj.get_value() / max(1.0, vadj.get_upper() - vadj.get_page_size())
        render_markdown_to_buffer(self.buffer, self._last_blocks, columns=columns)

        def restore() -> bool:
            vadj.set_value(ratio * max(0.0, vadj.get_upper() - vadj.get_page_size()))
            return False

        GLib.idle_add(restore)
        return False

    def _scroll_to_line(self, line_num: int, token=None) -> bool:
        if token is not None and self._token is not token:
            return False
        ok, it = self.buffer.get_iter_at_line(line_num - 1)
        if ok:
            self.view.scroll_to_iter(it, 0.0, True, 0.0, 0.15)
        return False

    def _scroll_to_bottom(self, token=None) -> bool:
        if token is not None and self._token is not token:
            return False
        adj = self.scroller.get_vadjustment()
        adj.set_value(max(0.0, adj.get_upper() - adj.get_page_size()))
        return False

    def _restore_scroll_pos(self, value: float, token=None) -> bool:
        if token is not None and self._token is not token:
            return False
        adj = self.scroller.get_vadjustment()
        max_val = max(0.0, adj.get_upper() - adj.get_page_size())
        adj.set_value(min(max(0.0, value), max_val))
        return False

    def _on_reload_tick(self) -> bool:
        if self.get_root() is None:
            return False
        if not self.get_visible() or not self._full_path or self._inflight:
            return True
        stamp = files_mod.file_stamp(self._full_path)
        if stamp is None:
            if not self._deleted:
                self._deleted = True
                self.deleted_label.set_visible(True)
                self.edit_btn.set_visible(False)
            return True
        if self._deleted or stamp != self._stamp:
            adj = self.scroller.get_vadjustment()
            cur_val = adj.get_value()
            at_bottom = adj.get_upper() > adj.get_page_size() and (cur_val + adj.get_page_size() >= adj.get_upper() - 12.0)
            self._load(preserve_scroll=cur_val, keep_bottom=at_bottom)
        return True
