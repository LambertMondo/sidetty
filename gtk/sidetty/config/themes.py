"""Thèmes de terminal, lus dans le fichier partagé avec la version terminal
(themes/themes.toml à la racine du dépôt)."""

import tomllib
from pathlib import Path

_HERE = Path(__file__).resolve().parents[1]  # le paquet sidetty
_CANDIDATES = [
    _HERE.parents[1] / "themes" / "themes.toml",  # dépôt : gtk/sidetty/ → racine/themes
    _HERE / "data" / "themes.toml",  # copie éventuelle à côté du paquet
]

# Repli si le fichier partagé est introuvable : les deux thèmes Adwaita.
_FALLBACK = {
    "adwaita-dark": {
        "name": "Adwaita (sombre / dark)",
        "foreground": "#e8e6e3",
        "background": "#1d1d20",
        "palette": [
            "#241f31", "#e01b24", "#2ec27e", "#f5c211", "#3584e4", "#c061cb", "#33c7de", "#c0bfbc",
            "#5e5c64", "#f66151", "#57e389", "#f8e45c", "#62a0ea", "#dc8add", "#5bc8dd", "#f6f5f4",
        ],
    },
    "adwaita-light": {
        "name": "Adwaita (clair / light)",
        "foreground": "#241f31",
        "background": "#fafafb",
        "palette": [
            "#241f31", "#c01c28", "#26a269", "#a0730a", "#1c71d8", "#813d9c", "#0f8296", "#9a9996",
            "#5e5c64", "#e01b24", "#2ec27e", "#c88800", "#3584e4", "#9141ac", "#1aa0b8", "#deddda",
        ],
    },
}


def load():
    """Dictionnaire ordonné id → {name, foreground, background, palette}."""
    for path in _CANDIDATES:
        try:
            data = tomllib.loads(path.read_text(encoding="utf-8"))
        except (OSError, tomllib.TOMLDecodeError):
            continue
        themes = {
            key: value
            for key, value in data.items()
            if isinstance(value, dict) and len(value.get("palette", [])) == 16 and "background" in value
        }
        if themes:
            for key, value in _FALLBACK.items():
                themes.setdefault(key, value)
            return themes
    return dict(_FALLBACK)


def is_dark(theme):
    color = theme["background"].lstrip("#")
    r, g, b = (int(color[i : i + 2], 16) / 255 for i in (0, 2, 4))
    return 0.2126 * r + 0.7152 * g + 0.0722 * b < 0.5
