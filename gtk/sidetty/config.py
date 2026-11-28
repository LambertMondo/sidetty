"""Réglages (config.toml, écrit à la main) et état (state.json, géré par l'app)."""

import json
import os
import sys
import tomllib
from pathlib import Path

try:
    from gi.repository import Gio, GLib
except ModuleNotFoundError:  # tests sans gi
    Gio = GLib = None

from .i18n import tr


def _user_config_dir():
    if GLib is not None:
        return Path(GLib.get_user_config_dir())
    return Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")


APP_ID = os.environ.get("SIDETTY_APP_ID", "io.github.LambertMondo.Sidetty")
CONFIG_DIR = Path(
    os.environ.get("SIDETTY_CONFIG_DIR")
    or _user_config_dir() / "sidetty"
)
DATA_DIR = Path(__file__).resolve().parent / "data"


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
}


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
    if not isinstance(settings.get("agents"), bool):
        settings["agents"] = DEFAULT_SETTINGS["agents"]
    raw_retention = settings.get("agents_retention_days")
    if isinstance(raw_retention, bool) or not isinstance(raw_retention, int) or raw_retention < 1:
        settings["agents_retention_days"] = DEFAULT_SETTINGS["agents_retention_days"]
    if not isinstance(settings.get("restore_session"), bool):
        settings["restore_session"] = DEFAULT_SETTINGS["restore_session"]
    if not settings.get("font"):
        settings["font"] = system_monospace_font()
    return settings


class State:
    """Petit magasin clé/valeur persistant (projets, tailles, préférences d'UI)."""

    def __init__(self, config_dir=None):
        self._dir = Path(config_dir) if config_dir is not None else CONFIG_DIR
        self.path = self._dir / "state.json"
        self.data = {}
        try:
            self.data = json.loads(self.path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            self.data = {}

    def get(self, key, default=None):
        return self.data.get(key, default)

    def set(self, key, value):
        self.data[key] = value

    def save(self):
        try:
            self._dir.mkdir(parents=True, exist_ok=True)
            tmp = self.path.with_suffix(".tmp")
            tmp.write_text(json.dumps(self.data, indent=2, ensure_ascii=False), encoding="utf-8")
            tmp.replace(self.path)
        except OSError as exc:
            print(tr("sidetty : impossible d'enregistrer l'état ({err})", err=exc), file=sys.stderr)
