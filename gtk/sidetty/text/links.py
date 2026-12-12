"""Repérage des liens (URL, chemins de fichiers, commits), résolution de chemins et étiquettes.

Bibliothèque standard uniquement, sans dépendance à GTK/gi.
"""

from __future__ import annotations

from dataclasses import dataclass
import os
import stat
import unicodedata

URL_REGEX = r"""\b(?:https?|ftp|file)://[^\s<>"'`]*[^\s<>"'`.,;:!?)\]}]"""
PATH_REGEX = (
    r"(?<![\w.\-+@~/])"
    r"(?:"
    r"(?:[\w.+@~/][\w.\-+@~/]*)?/(?=[\w.\-+@~]*[A-Za-z])[\w.\-+@~]*[\w+@~]"
    r"|"
    r"(?=[\w.\-+@~]*[A-Za-z])[\w.+@~][\w.\-+@~]*\.[A-Za-z0-9]{1,10}"
    r")"
    r"(?:(?![\w.\-+@~/])(?::[0-9]+(?::[0-9]+)?)?|(?=[.-]+(?![\w.\-+@~/])))"
)
COMMIT_REGEX = r"(?<![\w-])(?=[0-9a-f]*[0-9])(?=[0-9a-f]*[a-f])[0-9a-f]{7,40}(?![\w-])"

HINT_ALPHABET = "asdfjklghqwertyuiopzxcvbnm"

_SCHEMES = ("https://", "http://", "ftp://", "file://")
_URL_STOPS = frozenset("<>\"'`")
_URL_TRAILING_PUNCT = frozenset(".,;:!?)]}")
_PATH_EXTRA = frozenset("_.-+@~/")
_HEX_LOWER = frozenset("0123456789abcdef")


@dataclass(frozen=True)
class Link:
    kind: str  # "url" | "path" | "commit"
    start: int
    end: int
    text: str
    line: int | None = None
    col: int | None = None

    def copy_text(self) -> str:
        """Cible formatée pour la copie (inclut `:ligne` / `:ligne:colonne` pour un chemin)."""
        if self.kind == "path":
            if self.line is not None and self.col is not None:
                return f"{self.text}:{self.line}:{self.col}"
            if self.line is not None:
                return f"{self.text}:{self.line}"
        return self.text


def _match_scheme(line: str, pos: int) -> int:
    head = line[pos : pos + 8].lower()
    for scheme in _SCHEMES:
        if head.startswith(scheme):
            return len(scheme)
    return 0


def _is_word_char(ch: str) -> bool:
    return ch.isalnum() or ch == "_"


def _is_url_stop(ch: str) -> bool:
    return ch.isspace() or ch in _URL_STOPS


def _is_path_char(ch: str) -> bool:
    return ch.isalnum() or ch in _PATH_EXTRA


def _is_ascii_letter(ch: str) -> bool:
    return ("a" <= ch <= "z") or ("A" <= ch <= "Z")


def _is_ascii_alnum(ch: str) -> bool:
    return _is_ascii_letter(ch) or ("0" <= ch <= "9")


def _is_ascii_digit(ch: str) -> bool:
    return "0" <= ch <= "9"


def _is_commit_blocker(ch: str) -> bool:
    return ch.isalnum() or ch == "_" or ch == "-"


def _overlaps_any(spans: list[Link], start: int, end: int) -> bool:
    return any(start < s.end and s.start < end for s in spans)


def _has_name_dot_ext(comp: str) -> bool:
    dot_pos = comp.rfind(".")
    if dot_pos <= 0:
        return False
    ext = comp[dot_pos + 1 :]
    return 1 <= len(ext) <= 10 and all(_is_ascii_alnum(c) for c in ext)


def _parse_digits(line: str, pos: int) -> tuple[int, int | None] | None:
    n = len(line)
    if pos >= n or line[pos] != ":":
        return None
    end = pos + 1
    while end < n and _is_ascii_digit(line[end]):
        end += 1
    if end == pos + 1:
        return None
    val = int(line[pos + 1 : end])
    return end, (val if val > 0 else None)


def find_urls(line: str) -> list[Link]:
    """Repère toutes les URL (`http`, `https`, `ftp`, `file`) dans une ligne logique."""
    n = len(line)
    out: list[Link] = []
    i = 0
    while i < n:
        scheme_len = _match_scheme(line, i)
        if scheme_len and (i == 0 or not _is_word_char(line[i - 1])):
            body_start = i + scheme_len
            end = body_start
            while end < n and not _is_url_stop(line[end]):
                end += 1
            trimmed = end
            while trimmed > body_start and line[trimmed - 1] in _URL_TRAILING_PUNCT:
                trimmed -= 1
            if trimmed > body_start:
                out.append(Link("url", i, trimmed, line[i:trimmed]))
                i = end
                continue
        i += 1
    return out


def find_links(line: str) -> list[Link]:
    """Repère URL, chemins de fichiers et commits dans une ligne (triés par `start`, sans chevauchement)."""
    n = len(line)
    out = find_urls(line)

    # 2. Chemins de fichiers.
    i = 0
    while i < n:
        if not _is_path_char(line[i]):
            i += 1
            continue
        run_start = i
        while i < n and _is_path_char(line[i]):
            i += 1
        run_end = i
        trimmed = run_end
        while trimmed > run_start and line[trimmed - 1] in ".-":
            trimmed -= 1
        if trimmed == run_start:
            continue
        cand = line[run_start:trimmed]
        if cand[0] == "-" or cand[-1] == "/":
            continue
        if cand in (".", "..", "~") or all(c in "/." for c in cand):
            continue
        slash_pos = cand.rfind("/")
        last_comp = cand[slash_pos + 1 :] if slash_pos != -1 else cand
        if not any(_is_ascii_letter(c) for c in last_comp):
            continue
        if slash_pos == -1 and not _has_name_dot_ext(last_comp):
            continue

        span_end = trimmed
        line_num: int | None = None
        col_num: int | None = None
        parsed_line = _parse_digits(line, trimmed)
        if parsed_line is not None:
            span_end, line_num = parsed_line
            parsed_col = _parse_digits(line, span_end)
            if parsed_col is not None:
                span_end, col_num = parsed_col

        if not _overlaps_any(out, run_start, span_end):
            out.append(Link("path", run_start, span_end, cand, line_num, col_num))

    # 3. Identifiants de commit.
    j = 0
    while j < n:
        if line[j] not in _HEX_LOWER:
            j += 1
            continue
        start = j
        while j < n and line[j] in _HEX_LOWER:
            j += 1
        end = j
        length = end - start
        if not (7 <= length <= 40):
            continue
        prev_ok = start == 0 or not _is_commit_blocker(line[start - 1])
        next_ok = end == n or not _is_commit_blocker(line[end])
        if not (prev_ok and next_ok):
            continue
        token = line[start:end]
        has_digit = any("0" <= c <= "9" for c in token)
        has_letter = any("a" <= c <= "f" for c in token)
        if has_digit and has_letter and not _overlaps_any(out, start, end):
            out.append(Link("commit", start, end, token))

    out.sort(key=lambda item: item.start)
    return out


def resolve_path(
    text: str,
    cwd: str | os.PathLike[str],
    project_root: str | os.PathLike[str],
    *,
    home: str | os.PathLike[str] | None = None,
) -> tuple[str, str] | None:
    """Résout `text` en un fichier ordinaire à l'intérieur de `project_root`.

    Renvoie `(chemin absolu canonique, chemin relatif au projet avec '/')`, ou `None`.
    """
    cwd_s = os.fspath(cwd)
    root_s = os.fspath(project_root)
    if not os.path.isdir(root_s):
        return None
    root_real = os.path.realpath(root_s)
    home_s = os.fspath(home) if home is not None else os.path.expanduser("~")

    candidates: list[str] = []
    if text.startswith("~/"):
        candidates.append(os.path.join(home_s, text[2:]))
    elif os.path.isabs(text):
        candidates.append(text)
    else:
        candidates.append(os.path.join(cwd_s, text))
        candidates.append(os.path.join(root_s, text))
        if text.startswith(("a/", "b/")):
            stripped = text[2:]
            if stripped and not os.path.isabs(stripped):
                candidates.append(os.path.join(cwd_s, stripped))
                candidates.append(os.path.join(root_s, stripped))

    for cand in candidates:
        if not os.path.exists(cand):
            continue
        canon = os.path.realpath(cand)
        try:
            st = os.stat(canon)
        except OSError:
            continue
        if not stat.S_ISREG(st.st_mode):
            continue
        try:
            common = os.path.commonpath([root_real, canon])
        except ValueError:
            continue
        if common != root_real or canon == root_real:
            continue
        rel = os.path.relpath(canon, root_real).replace(os.sep, "/")
        return canon, rel
    return None


def hint_labels(n: int) -> list[str]:
    """Étiquettes clavier pour `n` candidats : 1 lettre si `n ≤ 26`, sinon 2 lettres (676 max)."""
    if n <= 0:
        return []
    alpha = HINT_ALPHABET
    length = len(alpha)
    if n <= length:
        return list(alpha[:n])
    count = min(n, length * length)
    return [alpha[i // length] + alpha[i % length] for i in range(count)]


def _char_display_width(ch: str) -> int:
    if unicodedata.combining(ch):
        return 0
    return 2 if unicodedata.east_asian_width(ch) in ("W", "F") else 1


def extract_visible_links(
    rows: list[tuple[int, str]],
    col_count: int,
) -> list[tuple[Link, list[tuple[int, int, int]]]]:
    """Détecte les liens sur les lignes visibles d'un terminal (lignes repliées regroupées).

    `rows` contient `(ligne_visible, texte_brut)` ; renvoie `[(Link, [(ligne_vis, col, largeur), ...])]`,
    trié de haut en bas puis de gauche à droite.
    """
    results: list[tuple[Link, list[tuple[int, int, int]]]] = []
    buf_chars: list[str] = []
    char_coords: list[tuple[int, int, int]] = []

    def flush() -> None:
        if not buf_chars:
            return
        line_text = "".join(buf_chars)
        for link in find_links(line_text):
            coords = char_coords[link.start : link.end]
            if not coords:
                continue
            segments: list[tuple[int, int, int]] = []
            for vis_row, col, w in coords:
                cell_w = max(w, 0)
                if segments and segments[-1][0] == vis_row:
                    prev_row, prev_col, prev_len = segments[-1]
                    end_col = max(prev_col + prev_len, col + cell_w)
                    segments[-1] = (prev_row, prev_col, max(1, end_col - prev_col))
                else:
                    segments.append((vis_row, col, max(1, cell_w)))
            results.append((link, segments))
        buf_chars.clear()
        char_coords.clear()

    wrap_threshold = max(1, col_count - 1)
    for idx, (vis_row, raw_text) in enumerate(rows):
        had_nl = raw_text.endswith("\n")
        clean = raw_text.rstrip("\r\n")
        col = 0
        for ch in clean:
            w = _char_display_width(ch)
            buf_chars.append(ch)
            char_coords.append((vis_row, col, w))
            col += w
        is_last = idx == len(rows) - 1
        wrapped = (not had_nl) and bool(clean) and col >= wrap_threshold and not is_last
        if not wrapped:
            flush()
    flush()
    return results
