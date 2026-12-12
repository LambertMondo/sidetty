"""Fenêtre GTK de l'assistant de premier lancement (5 étapes, aperçus en direct)."""

import math
import platform

from gi.repository import Adw, Gdk, GLib, Gtk, Pango, PangoCairo

from ...files import editor
from ...config import first_run, themes as theme_store
from ... import i18n
from ...config import CONFIG_DIR
from ...i18n import tr
from ..logo import LogoArea
from ...util import shorten_home


def _hex_to_rgb(value: str) -> tuple[float, float, float]:
    s = value.strip().lstrip("#")
    if len(s) != 6:
        return (0.5, 0.5, 0.5)
    return (int(s[0:2], 16) / 255.0, int(s[2:4], 16) / 255.0, int(s[4:6], 16) / 255.0)


def _rounded_rect(cr, x, y, w, h, r):
    r = min(r, w / 2, h / 2)
    cr.new_sub_path()
    cr.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    cr.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    cr.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    cr.arc(x + r, y + r, r, math.pi, 3 * math.pi / 2)
    cr.close_path()


class ThemeSampleArea(Gtk.DrawingArea):
    """Échantillon des 16 couleurs ANSI (2 × 8) et d'une ligne de texte du thème sélectionné."""

    __gtype_name__ = "SidettyThemeSample"

    def __init__(self, theme: dict):
        super().__init__()
        self._theme = theme
        self.set_content_height(92)
        self.set_hexpand(True)
        self.set_draw_func(self._draw)

    def set_theme(self, theme: dict) -> None:
        self._theme = theme
        self.queue_draw()

    def _draw(self, _area, cr, width, height):
        if width <= 4 or height <= 4:
            return
        bg = _hex_to_rgb(self._theme["background"])
        fg = _hex_to_rgb(self._theme["foreground"])
        palette = self._theme["palette"]

        # Fond arrondi aux couleurs du thème.
        _rounded_rect(cr, 1, 1, width - 2, height - 2, 10)
        cr.set_source_rgb(*bg)
        cr.fill_preserve()
        cr.set_source_rgba(fg[0], fg[1], fg[2], 0.18)
        cr.set_line_width(1.0)
        cr.stroke()

        pad_x = 12
        pad_y = 10
        gap = 6
        swatch_h = 18
        avail_w = max(80, width - pad_x * 2)
        swatch_w = (avail_w - gap * 7) / 8.0

        # Deux rangées de 8 pavés ANSI.
        for row in range(2):
            y = pad_y + row * (swatch_h + gap)
            for col in range(8):
                idx = row * 8 + col
                x = pad_x + col * (swatch_w + gap)
                _rounded_rect(cr, x, y, swatch_w, swatch_h, 4)
                cr.set_source_rgb(*_hex_to_rgb(palette[idx]))
                cr.fill()

        # Ligne « Texte d'exemple » dans les couleurs du thème.
        layout = PangoCairo.create_layout(cr)
        font = Pango.FontDescription.from_string("Monospace 10")
        layout.set_font_description(font)
        layout.set_text(tr("Texte d'exemple"), -1)
        cr.set_source_rgb(*fg)
        text_y = pad_y + 2 * (swatch_h + gap) + 4
        cr.move_to(pad_x, text_y)
        PangoCairo.show_layout(cr, layout)


class SetupWindow(Adw.Window):
    """Assistant de premier lancement (ou relancé depuis la palette / le menu)."""

    __gtype_name__ = "SidettySetupWindow"

    def __init__(self, app, *, first_run_mode=True, parent=None, on_done=None, on_preview_theme=None):
        super().__init__(application=app, default_width=560, default_height=610)
        self.app = app
        self._on_done = on_done
        self._on_preview_theme = on_preview_theme
        self._finished = False
        self._syncing = False

        system_lang = i18n.detect("auto")
        original_lang = i18n.current()
        current_theme = app.state.get("terminal_theme", "system")
        items = first_run.collect_instruction_items()
        self.setup = first_run.SetupState(
            first_run=first_run_mode,
            current_lang_setting=app.settings.get("language", "auto"),
            original_lang=original_lang,
            system_lang=system_lang,
            current_theme_id=current_theme,
            current_agents=app.settings.get("agents", True),
            themes_dict=theme_store.load(),
            instruction_items=items,
            current_editor=app.settings.get("editor"),
            current_open_in_editor=app.settings.get("path_links") == "editor",
        )

        self.setup.helix_download = bool(app.settings.get("helix_download", True)) and (
            editor.helix_asset(platform.machine()) is not None
        )

        # Premier lancement : anglais par défaut ; relance : langue courante.
        i18n.init(self.setup.preview_lang())

        if parent is not None:
            self.set_transient_for(parent)
            self.set_modal(True)
        self.set_icon_name(app.get_application_id())

        self._style_manager = Adw.StyleManager.get_default()
        self._dark_handler = self._style_manager.connect("notify::dark", self._on_dark_changed)

        self._build_ui()
        self._refresh_texts()
        self._update_step_ui()

        key_ctl = Gtk.EventControllerKey()
        key_ctl.connect("key-pressed", self._on_key_pressed)
        self.add_controller(key_ctl)
        self.connect("close-request", self._on_close_request)

        GLib.timeout_add(30, self._reveal_logo)

    # -- construction de l'interface ---------------------------------------- #

    def _build_ui(self):
        self.header = Adw.HeaderBar()
        self.header.set_show_title(True)

        root = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=12,
            margin_top=6,
            margin_bottom=16,
            margin_start=24,
            margin_end=24,
        )

        # Logo en haut avec fondu à la première apparition.
        self.logo_revealer = Gtk.Revealer(
            transition_type=Gtk.RevealerTransitionType.CROSSFADE,
            transition_duration=400,
            reveal_child=False,
        )
        self.logo_revealer.set_child(LogoArea(size=52))
        root.append(self.logo_revealer)

        # Progression : « ● ● ○ ○ ○ » et « Étape X sur 5 ».
        progress_row = Gtk.Box(spacing=10, halign=Gtk.Align.CENTER)
        self.dots_label = Gtk.Label()
        self.dots_label.add_css_class("setup-dots")
        self.step_label = Gtk.Label()
        self.step_label.add_css_class("dim-label")
        self.step_label.add_css_class("caption")
        progress_row.append(self.dots_label)
        progress_row.append(self.step_label)
        root.append(progress_row)

        # Pile des 5 étapes avec transition glissée.
        self.stack = Gtk.Stack(
            transition_type=Gtk.StackTransitionType.SLIDE_LEFT_RIGHT,
            transition_duration=200,
            vexpand=True,
            hexpand=True,
        )
        self.stack.add_named(self._build_language_page(), "language")
        self.stack.add_named(self._build_theme_page(), "theme")
        self.stack.add_named(self._build_agents_page(), "agents")
        self.stack.add_named(self._build_editor_page(), "editor")
        self.stack.add_named(self._build_opening_page(), "opening")
        self.stack.add_named(self._build_ready_page(), "ready")
        root.append(self.stack)

        # Barre d'actions en bas : Retour / Passer / Suivant (Commencer).
        actions = Gtk.Box(spacing=8, margin_top=6)
        self.back_btn = Gtk.Button()
        self.back_btn.connect("clicked", lambda *_: self._go_back())
        actions.append(self.back_btn)

        spacer = Gtk.Box(hexpand=True)
        actions.append(spacer)

        self.skip_btn = Gtk.Button()
        self.skip_btn.connect("clicked", lambda *_: self._skip())
        actions.append(self.skip_btn)

        self.next_btn = Gtk.Button()
        self.next_btn.add_css_class("suggested-action")
        self.next_btn.connect("clicked", lambda *_: self._go_next())
        actions.append(self.next_btn)
        root.append(actions)

        self.set_default_widget(self.next_btn)

        toolbar = Adw.ToolbarView()
        toolbar.add_top_bar(self.header)
        toolbar.set_content(root)
        self.set_content(toolbar)

    def _build_language_page(self):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        self.lang_title = Gtk.Label(xalign=0)
        self.lang_title.add_css_class("title-2")
        self.lang_desc = Gtk.Label(xalign=0, wrap=True)
        self.lang_desc.add_css_class("dim-label")
        box.append(self.lang_title)
        box.append(self.lang_desc)

        listbox = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        listbox.add_css_class("boxed-list")
        self._lang_rows = {}
        self._lang_radios = {}
        group_root = None
        for code in first_run.LANGUAGE_CHOICES:
            radio = Gtk.CheckButton()
            if group_root is None:
                group_root = radio
            else:
                radio.set_group(group_root)
            row = Adw.ActionRow(activatable_widget=radio)
            row.add_prefix(radio)
            radio.set_active(self.setup.language_choice == code)
            radio.connect("toggled", self._on_lang_toggled, code)
            listbox.append(row)
            self._lang_rows[code] = row
            self._lang_radios[code] = radio
        box.append(listbox)
        return box

    def _build_theme_page(self):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        self.theme_title = Gtk.Label(xalign=0)
        self.theme_title.add_css_class("title-2")
        self.theme_desc = Gtk.Label(xalign=0, wrap=True)
        self.theme_desc.add_css_class("dim-label")
        box.append(self.theme_title)
        box.append(self.theme_desc)

        listbox = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        listbox.add_css_class("boxed-list")
        self._theme_system_row = None
        self._theme_radios = {}
        group_root = None
        for theme_id in self.setup.theme_ids:
            radio = Gtk.CheckButton()
            if group_root is None:
                group_root = radio
            else:
                radio.set_group(group_root)
            title = "" if theme_id == "system" else self.setup.themes[theme_id].get("name", theme_id)
            row = Adw.ActionRow(title=title, activatable_widget=radio)
            row.add_prefix(radio)
            radio.set_active(self.setup.theme_id == theme_id)
            radio.connect("toggled", self._on_theme_toggled, theme_id)
            listbox.append(row)
            if theme_id == "system":
                self._theme_system_row = row
            self._theme_radios[theme_id] = radio

        scroller = Gtk.ScrolledWindow(
            hscrollbar_policy=Gtk.PolicyType.NEVER,
            vexpand=True,
            min_content_height=160,
        )
        scroller.set_child(listbox)
        box.append(scroller)

        self.theme_sample = ThemeSampleArea(self._resolved_theme_dict(self.setup.theme_id))
        box.append(self.theme_sample)
        return box

    def _build_agents_page(self):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        self.agents_title = Gtk.Label(xalign=0)
        self.agents_title.add_css_class("title-2")
        box.append(self.agents_title)

        main_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        main_list.add_css_class("boxed-list")
        self.agents_check = Gtk.CheckButton(active=self.setup.agents_enabled)
        self.agents_check.connect("toggled", self._on_agents_toggled)
        self.agents_row = Adw.ActionRow(activatable_widget=self.agents_check)
        self.agents_row.add_prefix(self.agents_check)
        main_list.append(self.agents_row)
        box.append(main_list)

        self.agents_desc = Gtk.Label(xalign=0, wrap=True)
        self.agents_desc.add_css_class("dim-label")
        box.append(self.agents_desc)

        self.instructions_box = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=8,
            margin_top=6,
            visible=self.setup.agents_enabled,
        )
        self.instr_heading = Gtk.Label(xalign=0)
        self.instr_heading.add_css_class("heading")
        self.instr_desc = Gtk.Label(xalign=0, wrap=True)
        self.instr_desc.add_css_class("dim-label")
        self.instructions_box.append(self.instr_heading)
        self.instructions_box.append(self.instr_desc)

        self._instr_rows = []
        self.instr_empty_label = None
        if not self.setup.instruction_items:
            self.instr_empty_label = Gtk.Label(xalign=0, wrap=True)
            self.instr_empty_label.add_css_class("dim-label")
            self.instructions_box.append(self.instr_empty_label)
        else:
            instr_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
            instr_list.add_css_class("boxed-list")
            for idx, item in enumerate(self.setup.instruction_items):
                chk = Gtk.CheckButton(active=item.checked, sensitive=not item.already_added)
                chk.connect("toggled", self._on_instruction_toggled, idx)
                row = Adw.ActionRow(
                    subtitle=shorten_home(str(item.path)),
                    activatable_widget=chk if not item.already_added else None,
                    sensitive=not item.already_added,
                )
                row.add_prefix(chk)
                instr_list.append(row)
                self._instr_rows.append((row, item))
            self.instructions_box.append(instr_list)

        box.append(self.instructions_box)
        return box

    def _build_editor_page(self):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        self.editor_title = Gtk.Label(xalign=0)
        self.editor_title.add_css_class("title-2")
        self.editor_desc = Gtk.Label(xalign=0, wrap=True)
        self.editor_desc.add_css_class("dim-label")
        box.append(self.editor_title)
        box.append(self.editor_desc)

        listbox = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        listbox.add_css_class("boxed-list")
        self._editor_rows = []
        group_root = None
        for idx, choice in enumerate(self.setup.editor_choices):
            radio = Gtk.CheckButton()
            if group_root is None:
                group_root = radio
            else:
                radio.set_group(group_root)
            row = Adw.ActionRow(activatable_widget=radio)
            row.add_prefix(radio)
            radio.set_active(self.setup.editor_idx == idx)
            radio.connect("toggled", self._on_editor_toggled, idx)
            listbox.append(row)
            self._editor_rows.append((row, radio, choice))

        scroller = Gtk.ScrolledWindow(
            hscrollbar_policy=Gtk.PolicyType.NEVER,
            vexpand=True,
            min_content_height=160,
        )
        scroller.set_child(listbox)
        box.append(scroller)

        self.editor_hint_label = Gtk.Label(
            xalign=0,
            wrap=True,
            margin_top=4,
            visible=False,
        )
        self.editor_hint_label.add_css_class("dim-label")
        box.append(self.editor_hint_label)

        self.editor_install_label = Gtk.Label(
            xalign=0,
            wrap=True,
            selectable=True,
            margin_top=4,
            visible=self.setup.helix_install_needed(),
        )
        self.editor_install_label.add_css_class("dim-label")
        box.append(self.editor_install_label)
        return box

    def _build_opening_page(self):
        """Étape « Clic sur un fichier » : aperçu à côté ou éditeur (réglage `path_links`)."""
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        self.opening_title = Gtk.Label(xalign=0)
        self.opening_title.add_css_class("title-2")
        self.opening_desc = Gtk.Label(xalign=0, wrap=True)
        self.opening_desc.add_css_class("dim-label")
        box.append(self.opening_title)
        box.append(self.opening_desc)
        listbox = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        listbox.add_css_class("boxed-list")
        self._opening_rows = []
        group_root = None
        for in_editor in (False, True):
            radio = Gtk.CheckButton()
            if group_root is None:
                group_root = radio
            else:
                radio.set_group(group_root)
            row = Adw.ActionRow(activatable_widget=radio)
            row.add_prefix(radio)
            radio.set_active(self.setup.open_in_editor == in_editor)
            radio.connect("toggled", self._on_opening_toggled, in_editor)
            listbox.append(row)
            self._opening_rows.append(row)
        box.append(listbox)
        return box

    def _on_opening_toggled(self, radio, in_editor):
        if self._syncing or not radio.get_active():
            return
        self.setup.open_in_editor = in_editor

    def _build_ready_page(self):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        self.ready_title = Gtk.Label(xalign=0)
        self.ready_title.add_css_class("title-2")
        self.ready_intro = Gtk.Label(xalign=0, wrap=True)
        self.ready_intro.add_css_class("dim-label")
        box.append(self.ready_title)
        box.append(self.ready_intro)

        grid = Gtk.Grid(column_spacing=16, row_spacing=6, margin_top=4, margin_bottom=4)
        self._shortcut_labels = []
        for row_idx, (key_id, desc_id) in enumerate(first_run.essential_shortcuts()):
            key_lbl = Gtk.Label(xalign=0)
            key_lbl.add_css_class("setup-shortcut-key")
            desc_lbl = Gtk.Label(xalign=0, hexpand=True)
            grid.attach(key_lbl, 0, row_idx, 1, 1)
            grid.attach(desc_lbl, 1, row_idx, 1, 1)
            self._shortcut_labels.append((key_lbl, key_id, desc_lbl, desc_id))
        box.append(grid)

        self.ready_note = Gtk.Label(xalign=0, wrap=True, margin_top=6)
        self.ready_note.add_css_class("dim-label")
        box.append(self.ready_note)
        return box

    # -- rafraîchissement des textes et thèmes ------------------------------ #

    def _reveal_logo(self):
        if self.logo_revealer.get_root() is not None:
            self.logo_revealer.set_reveal_child(True)
        return False

    def _resolved_theme_dict(self, theme_id: str) -> dict:
        theme = self.setup.themes.get(theme_id)
        if theme is not None:
            return theme
        key = "adwaita-dark" if self._style_manager.get_dark() else "adwaita-light"
        return self.setup.themes[key]

    def _apply_theme_preview(self, theme_id: str) -> None:
        theme = self.setup.themes.get(theme_id)
        if theme is None:
            configured = str(self.app.settings.get("theme", "system")).lower()
            scheme = {
                "dark": Adw.ColorScheme.FORCE_DARK,
                "light": Adw.ColorScheme.FORCE_LIGHT,
            }.get(configured, Adw.ColorScheme.DEFAULT)
            self._style_manager.set_color_scheme(scheme)
        else:
            scheme = Adw.ColorScheme.FORCE_DARK if theme_store.is_dark(theme) else Adw.ColorScheme.FORCE_LIGHT
            self._style_manager.set_color_scheme(scheme)
        self.theme_sample.set_theme(self._resolved_theme_dict(theme_id))
        if self._on_preview_theme is not None:
            self._on_preview_theme(theme_id)

    def _on_dark_changed(self, *_args):
        if self.setup.theme_id == "system":
            self.theme_sample.set_theme(self._resolved_theme_dict("system"))

    def _refresh_texts(self):
        title = tr("Bienvenue dans Sidetty") if self.setup.first_run else tr("Assistant de configuration")
        self.set_title(title)

        # Progression.
        self.dots_label.set_label(self.setup.step.dots())
        self.step_label.set_label(tr("Étape {step} sur {total}", step=self.setup.step.number, total=first_run.STEP_COUNT))

        # Étape 1 : Langue.
        self.lang_title.set_label(tr("Langue"))
        self.lang_desc.set_label(tr("Choisis la langue de l'interface. L'aperçu change en direct."))
        self._lang_rows["en"].set_title("English")
        self._lang_rows["fr"].set_title("Français")
        sys_name = first_run.native_lang_name(self.setup.system_lang)
        self._lang_rows["auto"].set_title(tr("Langue du système (actuellement : {lang})", lang=sys_name))

        # Étape 2 : Thème.
        self.theme_title.set_label(tr("Thème"))
        self.theme_desc.set_label(
            tr("Choisis les couleurs de tes terminaux. Tu pourras changer plus tard : palette → Affichage : thème…")
        )
        if self._theme_system_row is not None:
            self._theme_system_row.set_title(tr("Système (Adwaita clair ou sombre)"))
        self.theme_sample.queue_draw()

        # Étape 3 : Agents.
        self.agents_title.set_label(tr("Agents d'IA"))
        self.agents_row.set_title(tr("Afficher les agents qui travaillent pour tes projets (carré Agents)"))
        self.agents_desc.set_label(
            tr("Un carré apparaît dans la barre latérale dès qu'un agent tourne en arrière-plan, pour suivre son journal en direct.")
        )
        self.instr_heading.set_label(tr("Prévenir tes outils d'IA"))
        self.instr_desc.set_label(
            tr("Un court paragraphe est ajouté à leur fichier d'instructions pour qu'ils lancent leurs longues tâches là où tu peux les regarder.")
        )
        if self.instr_empty_label is not None:
            self.instr_empty_label.set_label(
                tr("Aucun fichier d'instructions trouvé. Tu pourras le faire plus tard : palette → Agents : instructions pour les IA.")
            )
        for row, item in self._instr_rows:
            label = f"{item.label} {tr('(déjà ajouté)')}" if item.already_added else item.label
            row.set_title(label)

        # Étape 4 : Éditeur.
        self.editor_title.set_label(tr("Éditeur"))
        self.editor_desc.set_label(
            tr("Pour ouvrir un fichier (chemin cliqué, aperçu, panneau Git, recherche) dans un éditeur qui tourne dans un terminal de sidetty.")
        )
        for row, _radio, choice in self._editor_rows:
            if choice.kind == "auto":
                row.set_title(tr("Automatique"))
                sub = (
                    tr("actuellement : {cmd}", cmd=self.setup.auto_editor)
                    if self.setup.auto_editor
                    else tr("aucun éditeur trouvé")
                )
                row.set_subtitle(sub)
            elif choice.kind == "current":
                row.set_title(tr("Garder la valeur actuelle"))
                row.set_subtitle(choice.command or "")
            elif choice.kind == "nano":
                row.set_title(tr("nano (recommandé)"))
                status = tr("installé") if choice.installed else tr("non installé")
                row.set_subtitle(f"{choice.command} · {status}")
            elif choice.kind == "helix":
                row.set_title(tr("Helix (modal)"))
                status = tr("installé") if choice.installed else tr("non installé")
                row.set_subtitle(f"{choice.command} · {status}")
            else:
                row.set_title(choice.label or "")
                status = tr("installé") if choice.installed else tr("non installé")
                row.set_subtitle(f"{choice.command} · {status}")
        self._refresh_editor_hint()
        hint = editor.helix_install_hint(self.setup.distro)
        if self.setup.helix_download:
            install_text = tr(
                "À la fin, sidetty télécharge Helix ({size} Mo, version officielle) : rien à installer à la main.",
                size=str(editor.HELIX_DOWNLOAD_MB),
            )
        elif hint is not None:
            install_text = tr("À la fin, un terminal s'ouvre avec « {cmd} » déjà tapé : appuie sur Entrée pour installer Helix.", cmd=hint)
        else:
            install_text = tr("Voir https://docs.helix-editor.com/install.html")
        self.editor_install_label.set_label(install_text)
        self.editor_install_label.set_visible(self.setup.helix_install_needed())

        # Étape 5 : Clic sur un fichier.
        self.opening_title.set_label(tr("Clic sur un fichier"))
        self.opening_desc.set_label(
            tr("Que faire quand tu cliques sur un fichier (chemin dans un terminal, fichiers du projet, ouverture rapide, recherche) ?")
        )
        self._opening_rows[0].set_title(tr("Aperçu à côté : lecture seule, avec coloration (bouton ✎ ou touche e pour l'éditeur)"))
        self._opening_rows[1].set_title(tr("Dans l'éditeur : le fichier s'ouvre directement pour être modifié"))

        # Étape 6 : Prêt.
        self.ready_title.set_label(tr("Tout est prêt"))
        self.ready_intro.set_label(tr("Les raccourcis essentiels pour démarrer :"))
        for key_lbl, key_id, desc_lbl, desc_id in self._shortcut_labels:
            key_lbl.set_label(tr(key_id))
            desc_lbl.set_label(tr(desc_id))
        self.ready_note.set_label(
            tr("Tu peux relancer cet assistant à tout moment : palette → Réglages : assistant de configuration…")
        )

        # Boutons.
        self.back_btn.set_label(tr("Retour"))
        self.skip_btn.set_label(tr("Passer"))
        self.next_btn.set_label(tr("Commencer") if self.setup.step == first_run.Step.READY else tr("Suivant"))

    def _update_step_ui(self):
        page_names = {
            first_run.Step.LANGUAGE: "language",
            first_run.Step.THEME: "theme",
            first_run.Step.AGENTS: "agents",
            first_run.Step.EDITOR: "editor",
            first_run.Step.OPENING: "opening",
            first_run.Step.READY: "ready",
        }
        self.stack.set_visible_child_name(page_names[self.setup.step])
        self.dots_label.set_label(self.setup.step.dots())
        self.step_label.set_label(tr("Étape {step} sur {total}", step=self.setup.step.number, total=first_run.STEP_COUNT))
        self.back_btn.set_sensitive(self.setup.step != first_run.Step.LANGUAGE)
        self.next_btn.set_label(tr("Commencer") if self.setup.step == first_run.Step.READY else tr("Suivant"))

    # -- événements --------------------------------------------------------- #

    def _on_lang_toggled(self, radio, code):
        if self._syncing or not radio.get_active():
            return
        preview = self.setup.select_language(code)
        i18n.init(preview)
        self._refresh_texts()

    def _on_theme_toggled(self, radio, theme_id):
        if self._syncing or not radio.get_active():
            return
        self.setup.select_theme(theme_id)
        self._apply_theme_preview(theme_id)

    def _on_agents_toggled(self, check):
        enabled = check.get_active()
        self.setup.set_agents_enabled(enabled)
        self.instructions_box.set_visible(enabled)

    def _on_instruction_toggled(self, check, idx):
        self.setup.toggle_instruction(idx, check.get_active())

    def _refresh_editor_hint(self):
        cmd_hint = self.setup.selected_editor_hint()
        self.editor_hint_label.set_label(cmd_hint or "")
        self.editor_hint_label.set_visible(cmd_hint is not None)

    def _on_editor_toggled(self, radio, idx):
        if self._syncing or not radio.get_active():
            return
        self.setup.select_editor(idx)
        self._refresh_editor_hint()
        self.editor_install_label.set_visible(self.setup.helix_install_needed())

    def _on_key_pressed(self, _ctl, keyval, _keycode, _state):
        if keyval == Gdk.KEY_Escape:
            self._skip()
            return True
        return False

    def _go_back(self):
        if self.setup.back():
            self._update_step_ui()

    def _go_next(self):
        outcome = self.setup.next()
        if outcome is None:
            self._update_step_ui()
            return
        self._finish(outcome)

    def _finish(self, outcome: first_run.SetupOutcome):
        if self._finished:
            return
        self._finished = True
        self._disconnect_signals()

        config_path = CONFIG_DIR / "config.toml"
        errors = first_run.apply_setup_outcome(outcome, config_path)

        lang_changed = outcome.effective_lang != self.setup.original_lang
        self.app.settings["language"] = outcome.language_setting
        self.app.settings["agents"] = outcome.agents_enabled
        if not outcome.editor_keep:
            self.app.settings["editor"] = [outcome.editor] if outcome.editor else None
        self.app.settings["path_links"] = "editor" if outcome.open_in_editor else "preview"
        # Relancé depuis la palette, la fenêtre principale garde ses libellés : la session reste
        # dans sa langue (pas d'interface à moitié traduite) et la nouvelle langue vaudra au
        # prochain lancement.
        i18n.init(outcome.effective_lang if self.setup.first_run else self.setup.original_lang)
        self.app.state.set("terminal_theme", outcome.theme_id)
        self.app.state.set("setup_done", True)
        self.app.state.save()

        if self._on_done is not None:
            self._on_done(
                skipped=False,
                outcome=outcome,
                lang_changed=lang_changed,
                errors=errors,
            )
        self.close()

    def _skip(self):
        if self._finished:
            return
        self._finished = True
        self._disconnect_signals()

        cancel = self.setup.cancel()
        i18n.init(cancel.restore_lang)
        self._apply_theme_preview(cancel.restore_theme_id)
        self.app.state.set("setup_done", True)
        self.app.state.save()

        if self._on_done is not None:
            self._on_done(
                skipped=True,
                outcome=None,
                lang_changed=False,
                errors=[],
            )
        self.close()

    def force_close(self):
        """Ferme sans déclencher Passer (appelé si l'application quitte explicitement)."""
        self._finished = True
        self._disconnect_signals()
        self.close()

    def _disconnect_signals(self):
        if self._dark_handler is not None:
            self._style_manager.disconnect(self._dark_handler)
            self._dark_handler = None

    def _on_close_request(self, *_args):
        if self._finished:
            return False
        self._skip()
        return True
