"""Réglages (config.toml, écrit à la main) et état (state.json, géré par l'app)."""

import json
import math
import os
import shlex
import sys
import tempfile
import tomllib
from pathlib import Path

try:
    from gi.repository import Gio, GLib
except ModuleNotFoundError:  # tests sans gi
    Gio = GLib = None

from ..i18n import N_, tr


def _user_config_dir():
    if GLib is not None:
        return Path(GLib.get_user_config_dir())
    return Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")


APP_ID = os.environ.get("SIDETTY_APP_ID", "io.github.LambertMondo.Sidetty")
CONFIG_DIR = Path(
    os.environ.get("SIDETTY_CONFIG_DIR")
    or _user_config_dir() / "sidetty"
)
DATA_DIR = Path(__file__).resolve().parents[1] / "data"


def _migrate_old_config():
    """Reprend une fois les réglages de l'ancien nom du projet (~/.config/terminux)."""
    if os.environ.get("SIDETTY_CONFIG_DIR") or CONFIG_DIR.exists():
        return
    old = _user_config_dir() / "terminux"
    if not old.is_dir():
        return
    try:
        CONFIG_DIR.mkdir(parents=True, exist_ok=True)
        for name in ("state.json", "tui-state.json", "config.toml"):
            if (old / name).is_file():
                (CONFIG_DIR / name).write_bytes((old / name).read_bytes())
    except OSError:
        pass


_migrate_old_config()

MAX_POLL_INTERVAL = 3600  # secondes entre deux sondages git, au plus

DEFAULT_SETTINGS = {
    # Police du terminal ; vide = police à chasse fixe du système.
    "font": "",
    "scrollback": 10000,
    # Shell lancé dans chaque terminal ; vide = shell de l'utilisateur.
    "shell": "",
    # "system", "dark" ou "light".
    "theme": "system",
    # Langue de l'interface : "auto" (système), "fr" ou "en".
    "language": "auto",
    # Intervalle (secondes) de rafraîchissement de git quand la fenêtre est active.
    "poll_interval": 3,
    # Commande qui reçoit sur l'entrée standard le diff et renvoie un message de
    # commit. Vide = `claude -p` (si Claude Code est installé).
    "commit_message_command": "",
    # Affichage du carré « Agents », balayage et variables d'environnement des agents.
    "agents": True,
    # Rétention (jours, >= 1) des dossiers d'agents terminés avant nettoyage automatique.
    "agents_retention_days": 7,
    # Restaurer les onglets, divisions et dossiers de chaque projet au redémarrage.
    "restore_session": True,
    "notifications": "active",
    # Éditeur pour ouvrir les fichiers (chaîne ou liste) ; vide = $VISUAL, $EDITOR ou Helix.
    "editor": None,
    # Où ouvrir l'éditeur : "split" (division à droite) ou "tab" (nouvel onglet).
    "editor_placement": "split",
    # Réutiliser l'éditeur déjà ouvert dans le projet.
    "editor_reuse": True,
    # Action sur Ctrl+clic et étiquettes sur un chemin : "preview" ou "editor".
    "path_links": "preview",
    # Coloration syntaxique de l'aperçu (texte brut si faux).
    "syntax_highlight": True,
    # sidetty télécharge Helix quand il manque (sinon : commande d'installation du système).
    "helix_download": True,
    # Diffs côte à côte (avant | après) quand la place le permet ; faux = une colonne.
    "diff_side_by_side": True,
    # Commandes personnalisées (tables [[commands]] : name, run, placement).
    "commands": [],
    # Commande préremplie (sans Entrée) dans le premier terminal d'un worktree créé.
    "worktree_prefill": None,
    # Vérifier une fois par jour si une nouvelle version est publiée.
    "check_updates": True,
    # sidetty-tui lancé depuis un terminal de sidetty : "ask" (demander), "here" (dans ce
    # terminal) ou "window" (sa propre fenêtre).
    "nested_launch": "ask",
}


def _parse_choice(raw, choices, default, unknown_msg):
    if raw is None:
        return default
    if isinstance(raw, str):
        text = raw.strip().lower()
    elif isinstance(raw, bool):
        text = "true" if raw else "false"
    else:
        text = str(raw)
    if text in choices:
        return text
    print(tr(unknown_msg, val=text), file=sys.stderr)
    return default


def system_monospace_font():
    if Gio is None:
        return "Monospace 11"
    try:
        source = Gio.SettingsSchemaSource.get_default()
        if source and source.lookup("org.gnome.desktop.interface", True):
            settings = Gio.Settings.new("org.gnome.desktop.interface")
            font = settings.get_string("monospace-font-name")
            if font:
                return font
    except GLib.Error:
        pass
    return "Monospace 11"


def load_settings(config_dir=None):
    settings = dict(DEFAULT_SETTINGS)
    path = (Path(config_dir) if config_dir is not None else CONFIG_DIR) / "config.toml"
    try:
        settings.update(tomllib.loads(path.read_text(encoding="utf-8")))
    except FileNotFoundError:
        pass
    except (OSError, tomllib.TOMLDecodeError) as exc:
        print(tr("sidetty : {path} ignoré ({err})", path=path, err=exc), file=sys.stderr)
    raw_lang = settings.get("language", "auto")
    if isinstance(raw_lang, str):
        val = raw_lang.strip().lower()
        if val in ("", "auto"):
            settings["language"] = "auto"
        elif val in ("fr", "en"):
            settings["language"] = val
        else:
            print(tr("sidetty : language inconnu (« {val} ») : utilisation de « auto »", val=raw_lang.strip()), file=sys.stderr)
            settings["language"] = "auto"
    else:
        print(tr("sidetty : language invalide : utilisation de « auto »"), file=sys.stderr)
        settings["language"] = "auto"
    raw_scrollback = settings.get("scrollback")
    if isinstance(raw_scrollback, bool) or not isinstance(raw_scrollback, int) or raw_scrollback < 1:
        settings["scrollback"] = DEFAULT_SETTINGS["scrollback"]
    # Même règle que la TUI : 0 (ou un type invalide) = valeur par défaut, sinon borné entre 1 s
    # et `MAX_POLL_INTERVAL` (au-delà, `GLib.timeout_add_seconds` déborderait au démarrage).
    raw_poll = settings.get("poll_interval")
    if isinstance(raw_poll, bool) or not isinstance(raw_poll, int) or raw_poll == 0:
        settings["poll_interval"] = DEFAULT_SETTINGS["poll_interval"]
    else:
        settings["poll_interval"] = min(max(raw_poll, 1), MAX_POLL_INTERVAL)
    if not isinstance(settings.get("agents"), bool):
        settings["agents"] = DEFAULT_SETTINGS["agents"]
    raw_retention = settings.get("agents_retention_days")
    if isinstance(raw_retention, bool) or not isinstance(raw_retention, int) or raw_retention < 1:
        settings["agents_retention_days"] = DEFAULT_SETTINGS["agents_retention_days"]
    if not isinstance(settings.get("restore_session"), bool):
        settings["restore_session"] = DEFAULT_SETTINGS["restore_session"]
    raw_editor = settings.get("editor")
    if raw_editor is None:
        settings["editor"] = None
    elif isinstance(raw_editor, str):
        try:
            argv = shlex.split(raw_editor)
        except ValueError as exc:
            print(tr("editor ignoré : {err}", err=exc), file=sys.stderr)
            settings["editor"] = None
        else:
            settings["editor"] = argv or None
    elif isinstance(raw_editor, list):
        if all(isinstance(item, str) for item in raw_editor):
            settings["editor"] = list(raw_editor) if any(item.strip() for item in raw_editor) else None
        else:
            print(tr("editor invalide : utilisation de l'éditeur par défaut"), file=sys.stderr)
            settings["editor"] = None
    else:
        print(tr("editor invalide : utilisation de l'éditeur par défaut"), file=sys.stderr)
        settings["editor"] = None
    settings["editor_placement"] = _parse_choice(
        settings.get("editor_placement"),
        ("split", "tab"),
        DEFAULT_SETTINGS["editor_placement"],
        N_("editor_placement inconnu (« {val} ») : utilisation de « split »"),
    )
    if not isinstance(settings.get("editor_reuse"), bool):
        settings["editor_reuse"] = DEFAULT_SETTINGS["editor_reuse"]
    if not isinstance(settings.get("syntax_highlight"), bool):
        settings["syntax_highlight"] = DEFAULT_SETTINGS["syntax_highlight"]
    if not isinstance(settings.get("helix_download"), bool):
        settings["helix_download"] = DEFAULT_SETTINGS["helix_download"]
    if not isinstance(settings.get("diff_side_by_side"), bool):
        settings["diff_side_by_side"] = DEFAULT_SETTINGS["diff_side_by_side"]
    settings["notifications"] = _parse_choice(
        settings.get("notifications"),
        ("active", "all", "off"),
        DEFAULT_SETTINGS["notifications"],
        N_("notifications inconnu (« {val} ») : utilisation de « active »"),
    )
    settings["path_links"] = _parse_choice(
        settings.get("path_links"),
        ("preview", "editor"),
        DEFAULT_SETTINGS["path_links"],
        N_("path_links inconnu (« {val} ») : utilisation de « preview »"),
    )
    raw_commands = settings.get("commands")
    commands = []
    if raw_commands is None:
        pass
    elif isinstance(raw_commands, list):
        for idx, entry in enumerate(raw_commands, start=1):
            if not isinstance(entry, dict):
                print(
                    tr("commande n° {n} ignorée : {err}", n=idx, err=tr("table attendue")),
                    file=sys.stderr,
                )
                continue
            raw_name = entry.get("name")
            if not isinstance(raw_name, str) or not raw_name.strip():
                print(
                    tr("commande n° {n} ignorée : {err}", n=idx, err=tr("name manquant ou invalide")),
                    file=sys.stderr,
                )
                continue
            raw_run = entry.get("run")
            if not isinstance(raw_run, str) or not raw_run.strip():
                print(
                    tr("commande n° {n} ignorée : {err}", n=idx, err=tr("run manquant ou invalide")),
                    file=sys.stderr,
                )
                continue
            raw_placement = entry.get("placement")
            if raw_placement is None:
                placement = "tab"
            else:
                if isinstance(raw_placement, str):
                    text = raw_placement.strip().lower()
                elif isinstance(raw_placement, bool):
                    text = "true" if raw_placement else "false"
                else:
                    text = str(raw_placement)
                if text in ("tab", "split"):
                    placement = text
                else:
                    print(
                        tr("commande n° {n} : placement inconnu (« {val} ») : utilisation de « tab »", n=idx, val=text),
                        file=sys.stderr,
                    )
                    placement = "tab"
            commands.append({"name": raw_name.strip(), "run": raw_run, "placement": placement})
    else:
        print(tr("commands invalide : tableau [[commands]] attendu"), file=sys.stderr)
    settings["commands"] = commands
    raw_prefill = settings.get("worktree_prefill")
    if raw_prefill is None:
        settings["worktree_prefill"] = None
    elif isinstance(raw_prefill, str):
        trimmed = raw_prefill.strip()
        settings["worktree_prefill"] = trimmed or None
    else:
        print(tr("worktree_prefill invalide : chaîne attendue"), file=sys.stderr)
        settings["worktree_prefill"] = None
    if not isinstance(settings.get("check_updates"), bool):
        settings["check_updates"] = DEFAULT_SETTINGS["check_updates"]
    settings["nested_launch"] = _parse_choice(
        settings.get("nested_launch"),
        ("ask", "here", "window"),
        DEFAULT_SETTINGS["nested_launch"],
        N_("nested_launch inconnu (« {val} ») : utilisation de « ask »"),
    )
    if not settings.get("font"):
        settings["font"] = system_monospace_font()
    return settings


def safe_float(value, default, *, min_value=None, max_value=None):
    """Convertit une valeur JSON en flottant fini borné ; renvoie `default` sinon."""
    if isinstance(value, bool):
        return default
    try:
        num = float(value)
    except (TypeError, ValueError, OverflowError):
        return default
    if not math.isfinite(num):
        return default
    if min_value is not None and num < min_value:
        num = min_value
    if max_value is not None and num > max_value:
        num = max_value
    return num


def safe_int(value, default, *, min_value=None, max_value=None):
    """Convertit une valeur JSON en entier borné (sans OverflowError sur inf/1e999) ; renvoie `default` sinon."""
    if isinstance(value, bool):
        return default
    try:
        if isinstance(value, float) and not math.isfinite(value):
            return default
        num = int(value)
    except (TypeError, ValueError, OverflowError):
        return default
    if min_value is not None and num < min_value:
        num = min_value
    if max_value is not None and num > max_value:
        num = max_value
    return num


class State:
    """Petit magasin clé/valeur persistant (projets, tailles, préférences d'UI)."""

    def __init__(self, config_dir=None):
        self._dir = Path(config_dir) if config_dir is not None else CONFIG_DIR
        self.path = self._dir / "state.json"
        self.data = {}
        try:
            loaded = json.loads(self.path.read_text(encoding="utf-8"))
            self.data = loaded if isinstance(loaded, dict) else {}
        except (OSError, ValueError):
            self.data = {}

    def get(self, key, default=None):
        return self.data.get(key, default)

    def set(self, key, value):
        self.data[key] = value

    def save(self):
        tmp = None
        try:
            self._dir.mkdir(parents=True, exist_ok=True)
            fd, tmp_name = tempfile.mkstemp(prefix=".state-", suffix=".tmp", dir=self._dir)
            tmp = Path(tmp_name)
            with os.fdopen(fd, "w", encoding="utf-8") as handle:
                handle.write(json.dumps(self.data, indent=2, ensure_ascii=False))
            tmp.replace(self.path)
            tmp = None
        except OSError as exc:
            print(tr("sidetty : impossible d'enregistrer l'état ({err})", err=exc), file=sys.stderr)
        finally:
            if tmp is not None:
                try:
                    tmp.unlink()
                except OSError:
                    pass
