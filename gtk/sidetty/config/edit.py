"""Écriture ciblée de config.toml : on ne remplace que des clés scalaires, sans réécrire le
reste du fichier (commentaires, tables, lien symbolique et permissions conservés).

Ce module n'importe jamais `gi` : il reste testable en CI avec la bibliothèque standard.
"""

from __future__ import annotations

import os
from pathlib import Path
import tomllib

from .. import i18n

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


def _advance_toml_state(text: str, state: str | None, bracket_depth: int) -> tuple[str | None, int]:
    """Met à jour l'état d'une chaîne multiligne (\"\"\" ou ''') et la profondeur `[…]`."""
    i = 0
    n = len(text)
    while i < n:
        if state is not None:
            if state == '"' and text[i] == "\\":
                i += 2
                continue
            if i + 2 < n and text[i : i + 3] == state * 3:
                end_q = i + 3
                while end_q < n and end_q < i + 5 and text[end_q] == state:
                    end_q += 1
                state = None
                i = end_q
                continue
            i += 1
            continue
        ch = text[i]
        if ch == "#":
            break
        if ch == '"':
            if i + 2 < n and text[i : i + 3] == '"""':
                state = '"'
                i += 3
            else:
                i += 1
                while i < n:
                    if text[i] == "\\":
                        i += 2
                    elif text[i] == '"':
                        i += 1
                        break
                    else:
                        i += 1
        elif ch == "'":
            if i + 2 < n and text[i : i + 3] == "'''":
                state = "'"
                i += 3
            else:
                i += 1
                while i < n:
                    if text[i] == "'":
                        i += 1
                        break
                    i += 1
        elif ch == "[":
            bracket_depth += 1
            i += 1
        elif ch == "]":
            bracket_depth = max(0, bracket_depth - 1)
            i += 1
        else:
            i += 1
    return state, bracket_depth


def _key_value_end_line(lines: list[str], start_idx: int, after_eq: str, limit: int) -> int:
    """Indice de la dernière ligne appartenant à la valeur d'une clé débutant à `start_idx`."""
    ml_quote, depth = _advance_toml_state(after_eq, None, 0)
    end = start_idx
    while (ml_quote is not None or depth > 0) and end + 1 < limit:
        end += 1
        ml_quote, depth = _advance_toml_state(lines[end], ml_quote, depth)
    return end


def _match_key_line(line: str, key: str) -> str | None:
    """Vérifie si `line` correspond à `^\\s*(<key>|"<key>"|'<key>')\\s*=` et renvoie la partie après `=`."""
    trimmed = line.lstrip(" \t")
    for candidate in (key, f'"{key}"', f"'{key}'"):
        if trimmed.startswith(candidate):
            rest = trimmed[len(candidate) :].lstrip(" \t")
            if rest.startswith("="):
                return rest[1:]
    return None


def _split_trailing_comment(text: str, ml_quote: str | None = None) -> tuple[str, str] | None:
    """Extrait `(espaces_avant_commentaire, "# ...")` hors chaîne (simple ou multiligne)."""
    i = 0
    n = len(text)
    state = ml_quote
    while i < n:
        if state is not None:
            if state == '"' and text[i] == "\\":
                i += 2
                continue
            if i + 2 < n and text[i : i + 3] == state * 3:
                end_q = i + 3
                while end_q < n and end_q < i + 5 and text[end_q] == state:
                    end_q += 1
                state = None
                i = end_q
                continue
            i += 1
            continue
        ch = text[i]
        if ch == '"':
            if i + 2 < n and text[i : i + 3] == '"""':
                state = '"'
                i += 3
            else:
                i += 1
                while i < n:
                    if text[i] == "\\":
                        i += 2
                    elif text[i] == '"':
                        i += 1
                        break
                    else:
                        i += 1
        elif ch == "'":
            if i + 2 < n and text[i : i + 3] == "'''":
                state = "'"
                i += 3
            else:
                i += 1
                while i < n:
                    if text[i] == "'":
                        i += 1
                        break
                    i += 1
        elif ch == "#":
            ws_start = i
            while ws_start > 0 and text[ws_start - 1] in (" ", "\t"):
                ws_start -= 1
            ws = text[ws_start:i] or " "
            return ws, text[i:]
        else:
            i += 1
    return None


def update_config_text(
    original: str,
    values: list[tuple[str, str | None]] | tuple[tuple[str, str | None], ...],
) -> str:
    """Met à jour (ou retire si `None`) des clés racine dans `config.toml` sans toucher au reste."""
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
    bracket_depth = 0
    for idx, line in enumerate(lines):
        if ml_quote is None and bracket_depth == 0 and line.lstrip(" \t").startswith("["):
            first_table_idx = idx
            break
        ml_quote, bracket_depth = _advance_toml_state(line, ml_quote, bracket_depth)

    inserted_at_end = False
    for key, value in values:
        limit = first_table_idx if first_table_idx is not None else len(lines)
        found_range: tuple[int, int] | None = None
        q: str | None = None
        depth = 0
        for idx in range(limit):
            if q is None and depth == 0:
                after_eq = _match_key_line(lines[idx], key)
                if after_eq is not None:
                    end_idx = _key_value_end_line(lines, idx, after_eq, limit)
                    found_range = (idx, end_idx)
                    break
            q, depth = _advance_toml_state(lines[idx], q, depth)

        if found_range is not None:
            start, end = found_range
            if value is not None:
                after_start = _match_key_line(lines[start], key) or ""
                if start == end:
                    tail, tail_quote = after_start, None
                else:
                    tail_quote, tail_depth = _advance_toml_state(after_start, None, 0)
                    for mid in range(start + 1, end):
                        tail_quote, tail_depth = _advance_toml_state(lines[mid], tail_quote, tail_depth)
                    tail = lines[end]
                comment_info = _split_trailing_comment(tail, tail_quote)
                if comment_info is not None:
                    ws, comment = comment_info
                    lines[start] = f"{key} = {value}{ws}{comment}"
                else:
                    lines[start] = f"{key} = {value}"
                if end > start:
                    del lines[start + 1 : end + 1]
                    if first_table_idx is not None:
                        first_table_idx -= end - start
            else:
                removed = end - start + 1
                del lines[start : end + 1]
                if first_table_idx is not None:
                    first_table_idx -= removed
        elif value is not None:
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


def set_config_values(
    path: str | Path,
    values: list[tuple[str, str | None]] | tuple[tuple[str, str | None], ...],
) -> None:
    """Met à jour (ou retire si `None`) de façon atomique des clés racine dans `config.toml`
    (garde commentaires, tables, liens symboliques et permissions)."""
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
