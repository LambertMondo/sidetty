"""Ouverture d'un fichier dans l'éditeur de l'utilisateur (Helix par défaut).

Bibliothèque standard uniquement, sans dépendance à GTK/gi. Même logique que
`tui/src/editor.rs`, vérifiée sur les mêmes données (`tests/fixtures/editor/cases.toml`).
"""

from __future__ import annotations

from collections.abc import Callable, Sequence
from dataclasses import dataclass
import os
import shlex
import stat

_SAFE_SHELL_EXTRA = frozenset("_+:,./-")
_REUSE_UNSAFE = frozenset("'\"\\%#|`")


@dataclass(frozen=True)
class Target:
    """Une cible à ouvrir : chemin absolu, ligne et colonne facultatives (à partir de 1)."""

    file: str
    line: int | None = None
    col: int | None = None


def _program_name(editor: Sequence[str]) -> str:
    """Nom de base du programme (`/usr/bin/hx` → `hx`)."""
    if not editor:
        return ""
    return editor[0].rsplit("/", 1)[-1]


def _is_helix(name: str) -> bool:
    return name in ("hx", "helix")


def _is_template(editor: Sequence[str]) -> bool:
    return any("{file}" in arg for arg in editor)


def _is_exec(path: str) -> bool:
    try:
        st = os.stat(path)
    except OSError:
        return False
    return stat.S_ISREG(st.st_mode) and bool(st.st_mode & 0o111)


def in_path(program: str) -> bool:
    """Vrai si `program` est exécutable : chemin donné tel quel, sinon cherché dans le `PATH`."""
    if not program:
        return False
    if "/" in program:
        return _is_exec(program)
    path_env = os.environ.get("PATH")
    if not path_env:
        return False
    for directory in path_env.split(os.pathsep):
        if _is_exec(os.path.join(directory or ".", program)):
            return True
    return False


def resolve(
    config: Sequence[str] | None,
    visual: str | None = None,
    env_editor: str | None = None,
    in_path_fn: Callable[[str], bool] | None = None,
) -> list[str] | None:
    """Éditeur à utiliser : réglage `editor`, puis `$VISUAL`, puis `$EDITOR`, puis Helix dans le `PATH`."""
    if config:
        return list(config)
    for var in (visual, env_editor):
        if not var:
            continue
        try:
            argv = shlex.split(var)
        except ValueError:
            continue
        if argv:
            return argv
    check = in_path_fn if in_path_fn is not None else in_path
    for name in ("hx", "helix"):
        if check(name):
            return [name]
    return None


def resolve_from_env(config: Sequence[str] | None) -> list[str] | None:
    """Éditeur résolu avec l'environnement réel du processus."""
    return resolve(config, os.environ.get("VISUAL"), os.environ.get("EDITOR"), in_path)


def build_argv(editor: Sequence[str], target: Target) -> list[str]:
    """Commande complète qui ouvre `target` dans `editor`."""
    if _is_template(editor):
        line = str(target.line if target.line is not None else 1)
        col = str(target.col if target.col is not None else 1)
        return [
            arg.replace("{file}", target.file).replace("{line}", line).replace("{col}", col)
            for arg in editor
        ]
    argv = list(editor)
    if target.line is None:
        argv.append(target.file)
        return argv
    name = _program_name(editor)
    if _is_helix(name):
        if target.col is not None:
            argv.append(f"{target.file}:{target.line}:{target.col}")
        else:
            argv.append(f"{target.file}:{target.line}")
        return argv
    if name in ("kak", "micro", "emacs") and target.col is not None:
        jump = f"+{target.line}:{target.col}"
    elif name == "nano" and target.col is not None:
        jump = f"+{target.line},{target.col}"
    else:
        jump = f"+{target.line}"
    argv.append(jump)
    argv.append(target.file)
    return argv


def quote(arg: str) -> str:
    """Cite un argument pour bash, zsh et fish : intact si sûr, sinon guillemets simples (`'` → `'\\''`)."""
    if arg and all((c.isascii() and c.isalnum()) or c in _SAFE_SHELL_EXTRA for c in arg):
        return arg
    return "'" + arg.replace("'", "'\\''") + "'"


def shell_line(argv: Sequence[str]) -> str:
    """Ligne tapée dans le shell (sans Entrée)."""
    return " ".join(quote(arg) for arg in argv)


def process_names(editor: Sequence[str]) -> tuple[str, ...]:
    """Noms de processus (`/proc/<pid>/comm`) qui comptent comme cet éditeur, pour le réutiliser."""
    name = _program_name(editor)
    if name in ("hx", "helix"):
        return ("hx", "helix")
    if name == "nvim":
        return ("nvim",)
    if name == "vim":
        return ("vim",)
    if name == "vi":
        return ("vi", "vim")
    return ()


def reuse_command(editor: Sequence[str], target: Target) -> str | None:
    """Commande à taper (après Échap, sans Entrée) dans un éditeur déjà ouvert ; None si impossible."""
    file = target.file
    if any(c.isspace() or c in _REUSE_UNSAFE for c in file):
        return None
    name = _program_name(editor)
    if _is_helix(name):
        if target.line is not None and target.col is not None:
            return f":open {file}:{target.line}:{target.col}"
        if target.line is not None:
            return f":open {file}:{target.line}"
        return f":open {file}"
    if name in ("nvim", "vim", "vi"):
        if target.line is not None:
            return f":drop +{target.line} {file}"
        return f":drop {file}"
    return None


def passthrough_keys(foreground: str | None) -> str:
    """Lettres des raccourcis `Alt+Maj` laissées au programme au premier plan (Helix : `Alt-U` et `Alt-C`)."""
    if foreground is not None and _is_helix(foreground):
        return "CU"
    return ""


def first_hunk_line(diff: str) -> int | None:
    """Première ligne (côté nouveau fichier) du premier bloc d'un diff unifié (`@@ -a,b +c,d @@` → `c`)."""
    for line in diff.splitlines():
        if line.startswith("@@ "):
            for word in line.split():
                if word.startswith("+"):
                    start = word[1:].split(",", 1)[0]
                    if start.isascii() and start.isdigit():
                        return max(1, int(start))
                    return None
            return None
    return None

