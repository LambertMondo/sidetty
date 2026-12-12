"""Logique de l'assistant de premier lancement.

Ce module n'importe jamais `gi` : il reste testable en CI avec la bibliothèque standard.
"""

from __future__ import annotations

from collections.abc import Callable, Sequence
from dataclasses import dataclass
from enum import IntEnum
import os
from pathlib import Path

from .. import agents, i18n
from ..files import editor
from . import themes as theme_store
from .edit import set_config_values

STEP_COUNT = 6
_UNSET = object()


# ------------------------------------------------------------------ #
# Logique de l'assistant
# ------------------------------------------------------------------ #


class Step(IntEnum):
    LANGUAGE = 0
    THEME = 1
    AGENTS = 2
    EDITOR = 3
    OPENING = 4
    READY = 5

    @property
    def number(self) -> int:
        return int(self) + 1

    def dots(self) -> str:
        cur = int(self)
        return " ".join("●" if i <= cur else "○" for i in range(STEP_COUNT))


LANGUAGE_CHOICES = ("en", "fr", "auto")


def native_lang_name(lang: str) -> str:
    """Nom de la langue dans sa propre langue (jamais traduit)."""
    return "Français" if lang == "fr" else "English"


def should_run_setup(setup_done: bool, env=None) -> bool:
    """Indique si l'assistant doit s'ouvrir au lancement."""
    env = os.environ if env is None else env
    return (not setup_done) and (not bool(env.get("SIDETTY_NO_SETUP")))


def normalize_language_setting(setting: str | None) -> str:
    if isinstance(setting, str):
        val = setting.strip().lower()
        if val in ("en", "fr"):
            return val
    return "auto"


def resolve_language(choice: str, system_lang: str) -> str:
    if choice in ("en", "fr"):
        return choice
    return system_lang


def language_toml_literal(choice: str) -> str:
    val = normalize_language_setting(choice)
    return f'"{val}"'


def essential_shortcuts() -> list[tuple[str, str]]:
    """Raccourcis essentiels affichés à la dernière étape (clés françaises à traduire)."""
    N_ = i18n.N_
    return [
        (N_("Ctrl+Espace · Alt+Maj+X"), N_("Palette de commandes")),
        (N_("Alt+Maj+O"), N_("Ajouter un projet")),
        (N_("Alt+Maj+T"), N_("Nouveau terminal")),
        (N_("Alt+Maj+D / Alt+Maj+E"), N_("Diviser à droite / en bas")),
        (N_("Alt+Maj+G"), N_("Carte Git")),
        (N_("Alt+Maj+F"), N_("Fichiers du projet")),
        (N_("Alt+Maj+A"), N_("Carré Agents")),
        (N_("Alt+Maj+H"), N_("Aide")),
    ]


@dataclass
class InstructionItem:
    label: str
    path: Path
    already_added: bool
    checked: bool


def collect_instruction_items(home: str | Path | None = None) -> list[InstructionItem]:
    """Détecte les fichiers d'instructions existants et marque ceux qui contiennent déjà le bloc."""
    items: list[InstructionItem] = []
    for label, path in agents.existing_instruction_files(home):
        try:
            content = path.read_text(encoding="utf-8")
            already = agents.INSTRUCTIONS_START in content
        except OSError:
            already = False
        items.append(InstructionItem(label=label, path=path, already_added=already, checked=already))
    return items


@dataclass(frozen=True)
class EditorChoice:
    kind: str  # "auto", "nano", "helix", "other", "current"
    label: str | None
    command: str | None
    installed: bool


def collect_editor_choices(in_path_fn: Callable[[str], bool] | None = None) -> list[EditorChoice]:
    """Construit la liste des choix d'éditeur : Automatique, nano (si installé, recommandé),
    Helix (toujours proposé), puis les éditeurs installés parmi `nvim`, `vim`, `micro`, `kak`, `emacs`."""
    if in_path_fn is None:
        # Helix téléchargé par sidetty compte comme installé (il sert pour `editor = "hx"`).
        managed = editor.managed_hx_from_env() is not None

        def check(program: str) -> bool:
            return editor.in_path(program) or (program == "hx" and managed)
    else:
        check = in_path_fn
    choices = [EditorChoice(kind="auto", label=None, command=None, installed=False)]
    if check("nano"):
        choices.append(EditorChoice(kind="nano", label=None, command="nano", installed=True))
    if check("hx"):
        choices.append(EditorChoice(kind="helix", label=None, command="hx", installed=True))
    elif check("helix"):
        choices.append(EditorChoice(kind="helix", label=None, command="helix", installed=True))
    else:
        choices.append(EditorChoice(kind="helix", label=None, command="hx", installed=False))
    for binary, name in (
        ("nvim", "Neovim"),
        ("vim", "Vim"),
        ("micro", "micro"),
        ("kak", "Kakoune"),
        ("emacs", "Emacs"),
    ):
        if check(binary):
            choices.append(EditorChoice(kind="other", label=name, command=binary, installed=True))
    return choices


def detect_auto_editor(
    visual: str | None = None,
    env_editor: str | None = None,
    in_path_fn: Callable[[str], bool] | None = None,
) -> str | None:
    """Ce que donnerait la résolution automatique (`$VISUAL`, `$EDITOR`, puis `nano` ou Helix)."""
    resolved = editor.resolve(None, visual, env_editor, in_path_fn)
    return " ".join(resolved) if resolved else None


def detect_auto_editor_from_env() -> str | None:
    resolved = editor.resolve_from_env(None)
    return " ".join(resolved) if resolved else None


def _initial_editor_index(choices: Sequence[EditorChoice], current_editor: Sequence[str] | None) -> int:
    if not current_editor or len(current_editor) != 1:
        return 0
    cmd = current_editor[0]
    for idx, choice in enumerate(choices):
        if choice.command == cmd:
            return idx
    if cmd in ("hx", "helix"):
        for idx, choice in enumerate(choices):
            if choice.kind == "helix":
                return idx
    return 0


@dataclass
class SetupOutcome:
    language_setting: str
    language_toml: str
    effective_lang: str
    theme_id: str
    agents_enabled: bool
    instruction_files_to_write: list[Path]
    editor: str | None = None
    # Vrai si l'utilisateur garde sa valeur actuelle de `editor` : rien n'est réécrit.
    editor_keep: bool = False
    # Helix choisi mais absent : un terminal s'ouvre à la fin avec la commande d'installation tapée.
    install_helix: bool = False
    # Clic sur un fichier : vrai = dans l'éditeur (`path_links = "editor"`), sinon aperçu.
    open_in_editor: bool = False

    def editor_toml(self) -> str | None:
        return f'"{self.editor}"' if self.editor else None


@dataclass
class SetupCancel:
    restore_lang: str
    restore_theme_id: str


class SetupState:
    """État de l'assistant (sans dépendance GTK)."""

    def __init__(
        self,
        *,
        first_run: bool,
        current_lang_setting: str | None,
        original_lang: str,
        system_lang: str,
        current_theme_id: str,
        current_agents: bool,
        themes_dict: dict | None = None,
        instruction_items: list[InstructionItem] | None = None,
        current_editor: Sequence[str] | None = None,
        editor_choices: list[EditorChoice] | None = None,
        auto_editor: str | None | object = _UNSET,
        distro: str | None | object = _UNSET,
        current_open_in_editor: bool = False,
    ):
        self.first_run = first_run
        self.step = Step.LANGUAGE
        self.system_lang = system_lang
        self.original_lang = original_lang
        self.themes = theme_store.load() if themes_dict is None else dict(themes_dict)
        self.theme_ids = ["system", *self.themes.keys()]
        self.original_theme_id = current_theme_id if current_theme_id in self.theme_ids else "system"

        if first_run:
            self.language_choice = "en"
        else:
            self.language_choice = normalize_language_setting(current_lang_setting)

        self.theme_id = self.original_theme_id
        self.agents_enabled = bool(current_agents)
        self.instruction_items = list(instruction_items) if instruction_items is not None else []
        self.editor_choices = list(editor_choices) if editor_choices is not None else collect_editor_choices()
        self.editor_idx = _initial_editor_index(self.editor_choices, current_editor)
        # Valeur actuelle hors liste (options, modèle, éditeur hors liste) : proposée et
        # présélectionnée pour ne pas l'effacer.
        if self.editor_idx == 0 and current_editor and any(a.strip() for a in current_editor):
            current = EditorChoice(kind="current", label=None, command=editor.shell_line(list(current_editor)), installed=True)
            self.editor_choices.insert(min(1, len(self.editor_choices)), current)
            self.editor_idx = min(1, len(self.editor_choices) - 1)
        self.auto_editor: str | None = (
            detect_auto_editor_from_env() if auto_editor is _UNSET else auto_editor  # type: ignore[assignment]
        )
        self.distro: str | None = (
            editor.distro_from_system() if distro is _UNSET else distro  # type: ignore[assignment]
        )
        # Étape « Clic sur un fichier » : vrai = dans l'éditeur, faux = aperçu à côté.
        self.open_in_editor = bool(current_open_in_editor)
        # sidetty téléchargera Helix à la fin s'il est choisi et absent (sinon : commande du système).
        self.helix_download = False

    def preview_lang(self) -> str:
        return resolve_language(self.language_choice, self.system_lang)

    def select_language(self, choice: str) -> str:
        self.language_choice = normalize_language_setting(choice)
        return self.preview_lang()

    def select_theme(self, theme_id: str) -> str:
        self.theme_id = theme_id if theme_id in self.theme_ids else "system"
        return self.theme_id

    def set_agents_enabled(self, enabled: bool) -> None:
        self.agents_enabled = bool(enabled)

    def toggle_instruction(self, index: int, checked: bool | None = None) -> bool:
        if not (0 <= index < len(self.instruction_items)):
            return False
        item = self.instruction_items[index]
        if item.already_added:
            return item.checked
        item.checked = (not item.checked) if checked is None else bool(checked)
        return item.checked

    def selected_editor(self) -> EditorChoice:
        return self.editor_choices[self.editor_idx]

    def select_editor(self, index: int) -> EditorChoice:
        if 0 <= index < len(self.editor_choices):
            self.editor_idx = index
        return self.selected_editor()

    def selected_editor_hint(self) -> str | None:
        """Court guide de commandes pour l'éditeur actuellement sélectionné (`None` si inconnu)."""
        choice = self.selected_editor()
        cmd = self.auto_editor if choice.kind == "auto" else choice.command
        return editor.command_hint(cmd)

    def helix_install_needed(self) -> bool:
        choice = self.selected_editor()
        return choice.kind == "helix" and not choice.installed

    def back(self) -> bool:
        if self.step == Step.LANGUAGE:
            return False
        self.step = Step(int(self.step) - 1)
        return True

    def next(self) -> SetupOutcome | None:
        if self.step == Step.READY:
            return self.finish()
        self.step = Step(int(self.step) + 1)
        return None

    def finish(self) -> SetupOutcome:
        to_write = (
            [it.path for it in self.instruction_items if it.checked and not it.already_added]
            if self.agents_enabled
            else []
        )
        selected = self.selected_editor() if self.editor_choices else None
        editor_keep = selected is not None and selected.kind == "current"
        selected_ed = None if editor_keep or selected is None else selected.command
        return SetupOutcome(
            language_setting=self.language_choice,
            language_toml=language_toml_literal(self.language_choice),
            effective_lang=self.preview_lang(),
            theme_id=self.theme_id,
            agents_enabled=self.agents_enabled,
            instruction_files_to_write=to_write,
            editor=selected_ed,
            editor_keep=editor_keep,
            install_helix=self.helix_install_needed(),
            open_in_editor=self.open_in_editor,
        )

    def cancel(self) -> SetupCancel:
        return SetupCancel(
            restore_lang=self.original_lang,
            restore_theme_id=self.original_theme_id,
        )


def apply_setup_outcome(
    outcome: SetupOutcome,
    config_path: str | Path,
    upsert_fn=agents.upsert_instructions,
) -> list[tuple[str, str]]:
    """Écrit `config.toml` et les fichiers d'instructions cochés ; renvoie les erreurs éventuelles
    sous forme `(titre, détail)` sans bloquer les autres opérations."""
    errors: list[tuple[str, str]] = []
    try:
        set_config_values(
            config_path,
            [
                ("language", outcome.language_toml),
                ("agents", "true" if outcome.agents_enabled else "false"),
                # « Garder la valeur actuelle » : la clé `editor` n'est ni réécrite ni retirée.
                *([] if outcome.editor_keep else [("editor", outcome.editor_toml())]),
                # Clic sur un fichier : « editor », ou clé retirée pour l'aperçu (valeur par défaut).
                ("path_links", '"editor"' if outcome.open_in_editor else None),
            ],
        )
    except (ValueError, OSError) as exc:
        errors.append(("config.toml", str(exc)))

    for path in outcome.instruction_files_to_write:
        try:
            upsert_fn(path)
        except OSError as exc:
            errors.append((i18n.tr("Instructions pour les IA"), f"{path}: {exc}"))
    return errors
