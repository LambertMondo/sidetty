"""Internationalisation : français (langue source) et anglais.

Le catalogue anglais (`i18n/en.toml`) et les consignes de commit sont partagés
avec la version terminal (sans dépendance à GTK/gi).
"""

import os
import re
import tomllib
from pathlib import Path

_HERE = Path(__file__).resolve().parent
_CANDIDATE_DIRS = [
    _HERE.parents[1] / "i18n",  # dépôt : gtk/sidetty/ → racine/i18n
    _HERE / "data" / "i18n",    # paquet installé (wheel)
]

_PLACEHOLDER_RE = re.compile(r"\{([^{}]+)\}")

# Français par défaut tant que `init()` n'a pas été appelé.
_lang = "fr"
_catalog = None
_prompts = {}


def _read_shared(filename):
    for directory in _CANDIDATE_DIRS:
        path = directory / filename
        try:
            return path.read_text(encoding="utf-8")
        except OSError:
            continue
    return None


def _get_catalog():
    global _catalog
    if _catalog is None:
        raw = _read_shared("en.toml")
        if raw is None:
            _catalog = {}
        else:
            try:
                data = tomllib.loads(raw)
                _catalog = {k: v for k, v in data.items() if isinstance(v, str)}
            except tomllib.TOMLDecodeError:
                _catalog = {}
    return _catalog


def _parse_locale_code(raw):
    code = re.split(r"[_.\-@]", raw.strip(), maxsplit=1)[0].lower()
    return "fr" if code == "fr" else "en"


def detect(setting=None, env=os.environ) -> str:
    """Renvoie « fr » ou « en » selon le réglage et les variables de locale."""
    if isinstance(setting, str):
        val = setting.strip().lower()
        if val in ("fr", "en"):
            return val
    language = env.get("LANGUAGE", "")
    if language:
        first = language.split(":", 1)[0].strip()
        if first:
            return _parse_locale_code(first)
    for var in ("LC_ALL", "LC_MESSAGES", "LANG"):
        val = env.get(var, "")
        if val and val.strip():
            return _parse_locale_code(val)
    return "en"


def init(setting=None) -> None:
    """Fixe la langue active du processus (peut être rappelée)."""
    global _lang
    _lang = detect(setting)


def current() -> str:
    """Renvoie la langue active (« fr » ou « en »)."""
    return _lang


def _substitute(template, values):
    if not values:
        return template
    return _PLACEHOLDER_RE.sub(
        lambda m: str(values[m.group(1)]) if m.group(1) in values else m.group(0),
        template,
    )


def tr(s, /, **kw) -> str:
    """Traduit `s` et remplace littéralement chaque `{nom}` fourni."""
    template = _get_catalog().get(s, s) if _lang == "en" else s
    return _substitute(template, kw)


def tr_n(one, other, n, **kw) -> str:
    """Traduit une forme singulier/pluriel et substitue `{n}` automatiquement."""
    singular = (n <= 1) if _lang == "fr" else (n == 1)
    key = one if singular else other
    template = _get_catalog().get(key, key) if _lang == "en" else key
    values = dict(kw)
    values["n"] = n
    return _substitute(template, values)


def N_(s):
    """Marque une clé française traduite plus tard (tables au niveau du module)."""
    return s


def commit_prompt() -> str:
    """Consigne de rédaction du message de commit dans la langue active."""
    if _lang not in _prompts:
        filename = "commit_prompt.en.txt" if _lang == "en" else "commit_prompt.fr.txt"
        _prompts[_lang] = _read_shared(filename) or ""
    return _prompts[_lang]
