"""Logique de l'assistant de premier lancement.

Ce module n'importe jamais `gi` : il reste testable en CI avec la bibliothèque standard.
"""

from __future__ import annotations

from dataclasses import dataclass
from enum import IntEnum
import os
from pathlib import Path

from . import agents, i18n, themes as theme_store
from .config_edit import set_config_values

STEP_COUNT = 4


# ------------------------------------------------------------------ #
# Logique de l'assistant
# ------------------------------------------------------------------ #


class Step(IntEnum):
    LANGUAGE = 0
    THEME = 1
    AGENTS = 2
    READY = 3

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
        (N_("Ctrl+Espace"), N_("Palette de commandes")),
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


@dataclass
class SetupOutcome:
    language_setting: str
    language_toml: str
    effective_lang: str
    theme_id: str
    agents_enabled: bool
    instruction_files_to_write: list[Path]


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
        return SetupOutcome(
            language_setting=self.language_choice,
            language_toml=language_toml_literal(self.language_choice),
            effective_lang=self.preview_lang(),
            theme_id=self.theme_id,
            agents_enabled=self.agents_enabled,
            instruction_files_to_write=to_write,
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
