"""Écriture ciblée de config.toml : on ne remplace que des clés scalaires, sans réécrire le
reste du fichier (commentaires, tables, lien symbolique et permissions conservés).

Ce module n'importe jamais `gi` : il reste testable en CI avec la bibliothèque standard.
"""

from __future__ import annotations

import os
from pathlib import Path
import tomllib

from . import i18n

_TMP_SEQ = 0


# ------------------------------------------------------------------ #
# Écriture ciblée de config.toml
# ------------------------------------------------------------------ #


def _resolve_symlink(path: Path) -> Path:
    """Résout la cible finale d'un lien symbolique (même s'il pointe vers un fichier absent)."""
    if not path.is_symlink():
        return path
    try:
        return path.resolve(strict=True)
    except FileNotFoundError:
        cur = path
        for _ in range(40):
            if not cur.is_symlink():
                return cur
            target = Path(os.readlink(cur))
            cur = target if target.is_absolute() else cur.parent / target
        raise OSError("trop de niveaux de liens symboliques")


def _advance_multiline_quote(line: str, state: str | None) -> str | None:
    """Met à jour l'état d'une chaîne TOML multiligne (\"\"\" ou ''') sur une ligne."""
    i = 0
    n = len(line)
    while i < n:
        if state is not None:
            if state == '"' and line[i] == "\\":
                i += 2
                continue
            if i + 2 < n and line[i : i + 3] == state * 3:
                state = None
                i += 3
                continue
            i += 1
            continue
        ch = line[i]
        if ch == "#":
            break
        if ch == '"':
            if i + 2 < n and line[i : i + 3] == '"""':
                state = '"'
                i += 3
            else:
                i += 1
                while i < n:
                    if line[i] == "\\":
                        i += 2
                    elif line[i] == '"':
                        i += 1
                        break
                    else:
                        i += 1
        elif ch == "'":
            if i + 2 < n and line[i : i + 3] == "'''":
                state = "'"
                i += 3
            else:
                i += 1
                while i < n:
                    if line[i] == "'":
                        i += 1
                        break
                    i += 1
        else:
            i += 1
    return state


def _match_key_line(line: str, key: str) -> str | None:
    """Vérifie si `line` correspond à `^\\s*<key>\\s*=` et renvoie la partie après `=`."""
    trimmed = line.lstrip(" \t")
    if not trimmed.startswith(key):
        return None
    rest = trimmed[len(key) :].lstrip(" \t")
    if not rest.startswith("="):
        return None
    return rest[1:]


def _split_trailing_comment(after_eq: str) -> tuple[str, str] | None:
    """Extrait `(espaces_avant_commentaire, "# ...")` hors chaîne dans la partie après `=`."""
    i = 0
    n = len(after_eq)
    in_double = False
    in_single = False
    while i < n:
        ch = after_eq[i]
        if in_double:
            if ch == "\\":
                i += 2
                continue
            if ch == '"':
                in_double = False
            i += 1
        elif in_single:
            if ch == "'":
                in_single = False
            i += 1
        else:
            if ch == '"':
                in_double = True
            elif ch == "'":
                in_single = True
            elif ch == "#":
                ws_start = i
                while ws_start > 0 and after_eq[ws_start - 1] in (" ", "\t"):
                    ws_start -= 1
                ws = after_eq[ws_start:i] or " "
                return ws, after_eq[i:]
            i += 1
    return None


def update_config_text(original: str, values: list[tuple[str, str]] | tuple[tuple[str, str], ...]) -> str:
    """Met à jour des clés scalaires dans le texte de `config.toml` sans toucher au reste."""
    invalid_msg = i18n.tr("config.toml contient une erreur : tes choix n'y ont pas été enregistrés")
    try:
        tomllib.loads(original)
    except tomllib.TOMLDecodeError as exc:
        raise ValueError(invalid_msg) from exc

    had_trailing_nl = original == "" or original.endswith("\n")
    if original == "":
        lines: list[str] = []
    else:
        trimmed = original[:-1] if original.endswith("\n") else original
        lines = trimmed.split("\n")

    first_table_idx: int | None = None
    ml_quote: str | None = None
    for idx, line in enumerate(lines):
        if ml_quote is None and line.lstrip(" \t").startswith("["):
            first_table_idx = idx
            break
        ml_quote = _advance_multiline_quote(line, ml_quote)

    inserted_at_end = False
    for key, value in values:
        limit = first_table_idx if first_table_idx is not None else len(lines)
        found = False
        q: str | None = None
        for idx in range(limit):
            if q is None:
                after_eq = _match_key_line(lines[idx], key)
                if after_eq is not None:
                    comment_info = _split_trailing_comment(after_eq)
                    if comment_info is not None:
                        ws, comment = comment_info
                        lines[idx] = f"{key} = {value}{ws}{comment}"
                    else:
                        lines[idx] = f"{key} = {value}"
                    found = True
                    break
            q = _advance_multiline_quote(lines[idx], q)
        if not found:
            new_line = f"{key} = {value}"
            if first_table_idx is not None:
                lines.insert(first_table_idx, new_line)
                first_table_idx += 1
            else:
                lines.append(new_line)
                inserted_at_end = True

    out = "\n".join(lines)
    if lines and (had_trailing_nl or inserted_at_end):
        out += "\n"
    try:
        tomllib.loads(out)
    except tomllib.TOMLDecodeError as exc:
        raise ValueError(invalid_msg) from exc
    return out


def set_config_values(path: str | Path, values: list[tuple[str, str]] | tuple[tuple[str, str], ...]) -> None:
    """Met à jour de façon atomique des valeurs scalaires dans `config.toml` (garde commentaires,
    tables, liens symboliques et permissions)."""
    global _TMP_SEQ
    target = _resolve_symlink(Path(path))
    try:
        st = target.stat()
        mode = st.st_mode & 0o7777
        original = target.read_text(encoding="utf-8")
    except FileNotFoundError:
        mode = 0o644
        original = ""

    updated = update_config_text(original, values)

    target.parent.mkdir(parents=True, exist_ok=True)
    _TMP_SEQ += 1
    tmp = target.parent / f".{target.name}.sidetty-{os.getpid()}-{_TMP_SEQ}.tmp"
    flags = os.O_WRONLY | os.O_CREAT | os.O_TRUNC
    fd = os.open(tmp, flags, mode)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write(updated)
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(tmp, mode)
        os.replace(tmp, target)
    except Exception:
        try:
            tmp.unlink()
        except OSError:
            pass
        raise
