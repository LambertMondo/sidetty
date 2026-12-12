"""Modèle d'un diff unifié (`git diff`, `git show`) pour l'affichage : lignes typées avec leurs
numéros, parties modifiées à l'intérieur des lignes, lignes appariées pour l'affichage côte à
côte, débuts des blocs modifiés.

Calculs purs, sans gi. Même logique que `tui/src/git/diff.rs`, vérifiée sur les mêmes données
(`tests/fixtures/diff/cases.toml`).
"""

from __future__ import annotations

from dataclasses import dataclass, field

from ..text.highlight import DIM
from ..i18n import tr

# Au-delà, le reste du diff n'est pas affiché.
MAX_LINES = 40_000
# Au-delà (en morceaux), une ligne n'est pas comparée mot à mot.
_MAX_TOKENS = 300

_META = (
    "index ", "--- ", "+++ ", "new file mode", "deleted file mode", "similarity index",
    "dissimilarity index", "rename from", "rename to", "copy from", "copy to", "old mode",
    "new mode", "Binary files",
)

CHANGE = ("del", "add")
CODE = ("context", "del", "add")


@dataclass
class Row:
    """Une ligne du diff. `kind` : header, file, meta, hunk, context, del, add, nonewline.
    Pour les lignes de code, `text` est le contenu sans le signe ; sinon, la ligne entière.
    Tabulations remplacées par 4 espaces."""

    kind: str
    text: str
    old: int | None = None
    new: int | None = None
    file: int | None = None


@dataclass
class Model:
    rows: list[Row] = field(default_factory=list)
    files: list[str] = field(default_factory=list)
    # Parties modifiées de chaque ligne (positions en caractères), vide si aucune.
    emphasis: list[list[tuple[int, int]]] = field(default_factory=list)
    # Nombre de lignes non affichées (diff trop long).
    truncated: int = 0


def _path_from_diff_line(line: str) -> str:
    i = line.rfind(" b/")
    if i >= 0:
        return line[i + 3:]
    parts = line.split()
    return parts[-1] if parts else ""


def _path_from_marker(line: str) -> str | None:
    rest = line[4:].split("\t", 1)[0].rstrip()
    if rest in ("/dev/null", ""):
        return None
    for prefix in ("a/", "b/"):
        if rest.startswith(prefix):
            return rest[len(prefix):]
    return rest


def _hunk_starts(line: str) -> tuple[int, int, int] | None:
    """Numéros de début `(old, new, prefix_len)` d'un en-tête `@@ -a,b +c,d @@` ou `@@@ … @@@`."""
    at_count = len(line) - len(line.lstrip("@"))
    if at_count < 2 or len(line) <= at_count or line[at_count] != " ":
        return None
    old: int | None = None
    new: int | None = None
    for word in line[at_count + 1 :].split():
        if word.startswith("@"):
            break
        if word.startswith("-") and old is None:
            try:
                old = int(word[1:].split(",", 1)[0])
            except ValueError:
                return None
        elif word.startswith("+") and new is None:
            try:
                new = int(word[1:].split(",", 1)[0])
            except ValueError:
                return None
    if old is None or new is None:
        return None
    return old, new, at_count - 1


def parse(text: str) -> Model:
    """Analyse un diff unifié (standard ou combiné `diff --cc`)."""
    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    model = Model(truncated=max(0, len(lines) - MAX_LINES))
    old = new = 0
    in_hunk = False
    prefix_len = 1
    file = None
    for raw in lines[:MAX_LINES]:
        line = raw[:-1] if raw.endswith("\r") else raw
        expanded = line.replace("\t", "    ")
        if line.startswith(("diff --git", "diff --cc", "diff --combined")):
            in_hunk = False
            prefix_len = 2 if line.startswith(("diff --cc", "diff --combined")) else 1
            model.files.append(_path_from_diff_line(line))
            file = len(model.files) - 1
            row = Row("file", expanded, file=file)
        elif not in_hunk and line.startswith(_META):
            if line.startswith(("+++ ", "--- ")) and file is not None:
                path = _path_from_marker(line)
                if path is not None and (line.startswith("+++ ") or not model.files[file]):
                    model.files[file] = path
            row = Row("meta", expanded, file=file)
        elif line.startswith("@@"):
            starts = _hunk_starts(line)
            if starts is not None:
                old, new, prefix_len = starts
            in_hunk = True
            row = Row("hunk", expanded, file=file)
        elif in_hunk and line.startswith("\\"):
            row = Row("nonewline", expanded, file=file)
        elif in_hunk and len(line) >= prefix_len and all(c in " +-" for c in line[:prefix_len]):
            prefix = line[:prefix_len]
            content = line[prefix_len:].replace("\t", "    ")
            has_minus = "-" in prefix
            has_plus = "+" in prefix
            # Dans un diff combiné (`diff --cc`), la colonne 0 correspond au premier parent (`old`).
            in_old = (prefix[0] == "-") if has_minus else (prefix[0] == " ")
            in_new = not has_minus
            row_old = old if in_old else None
            row_new = new if in_new else None
            if in_old:
                old += 1
            if in_new:
                new += 1
            kind = "del" if has_minus else ("add" if has_plus else "context")
            row = Row(kind, content, row_old, row_new, file)
        else:
            in_hunk = False
            prefix_len = 1
            file = None
            row = Row("header", expanded)
        model.rows.append(row)
    model.emphasis = [[] for _ in model.rows]
    for dels, adds in _change_groups(model.rows):
        for d, a in zip(dels, adds):
            found = intraline(model.rows[d].text, model.rows[a].text)
            if found is not None:
                model.emphasis[d], model.emphasis[a] = found
    return model


def _change_groups(rows: list[Row]) -> list[tuple[list[int], list[int]]]:
    """Groupes de lignes modifiées : lignes retirées puis lignes ajoutées qui les suivent
    (en sautant un éventuel `\\ No newline at end of file` intercalé)."""
    groups = []
    i = 0
    while i < len(rows):
        if rows[i].kind not in CHANGE:
            i += 1
            continue
        dels = []
        while i < len(rows) and rows[i].kind == "del":
            dels.append(i)
            i += 1
        while i < len(rows) and rows[i].kind == "nonewline":
            i += 1
        adds = []
        while i < len(rows) and rows[i].kind == "add":
            adds.append(i)
            i += 1
        groups.append((dels, adds))
    return groups


def split_rows(rows: list[Row]) -> list[tuple]:
    """Lignes de l'affichage côte à côte : `("full", i)` ou `("pair", avant, après)`, avec
    `None` pour une case vide."""
    out: list[tuple] = []
    i = 0
    while i < len(rows):
        kind = rows[i].kind
        if kind == "context":
            out.append(("pair", i, i))
            i += 1
        elif kind in CHANGE:
            dels = []
            while i < len(rows) and rows[i].kind == "del":
                dels.append(i)
                i += 1
            trail_nnl = []
            while i < len(rows) and rows[i].kind == "nonewline":
                trail_nnl.append(i)
                i += 1
            adds = []
            while i < len(rows) and rows[i].kind == "add":
                adds.append(i)
                i += 1
            for t in range(max(len(dels), len(adds))):
                out.append(("pair", dels[t] if t < len(dels) else None, adds[t] if t < len(adds) else None))
            for n_idx in trail_nnl:
                out.append(("full", n_idx))
        else:
            out.append(("full", i))
            i += 1
    return out


def change_starts(rows: list[Row]) -> list[int]:
    """Débuts des blocs modifiés (lignes retirées ou ajoutées qui se suivent)."""
    starts = []
    for i, r in enumerate(rows):
        if r.kind not in CHANGE:
            continue
        prev = i - 1
        while prev >= 0 and rows[prev].kind == "nonewline":
            prev -= 1
        if prev < 0 or rows[prev].kind not in CHANGE:
            starts.append(i)
    return starts


def split_change_starts(rows: list[Row], split: list[tuple]) -> list[int]:
    """Débuts des blocs modifiés de l'affichage côte à côte, en indices de `split`."""

    def changed(s):
        if s[0] != "pair":
            return False
        return any(i is not None and rows[i].kind in CHANGE for i in s[1:])

    return [i for i, s in enumerate(split) if changed(s) and (i == 0 or not changed(split[i - 1]))]


def _is_word(c: str) -> bool:
    return c.isalnum() or c == "_"


def _tokenize(s: str) -> list[tuple[int, int]]:
    """Morceaux d'une ligne : mots (lettres, chiffres, `_`), suites d'espaces, autres caractères seuls."""
    out = []
    i = 0
    while i < len(s):
        c = s[i]
        j = i + 1
        if _is_word(c):
            while j < len(s) and _is_word(s[j]):
                j += 1
        elif c.isspace():
            while j < len(s) and s[j].isspace():
                j += 1
        out.append((i, j))
        i = j
    return out


def intraline(a: str, b: str):
    """Parties modifiées de deux lignes appariées (retirée, ajoutée), en positions de caractères,
    d'après la plus longue suite commune de morceaux. `None` si les lignes sont identiques, trop
    longues, ou trop différentes pour que le détail aide (moins de 40 % en commun)."""
    if a == b:
        return None
    ta, tb = _tokenize(a), _tokenize(b)
    if len(ta) > _MAX_TOKENS or len(tb) > _MAX_TOKENS:
        return None
    wa = [a[s:e] for s, e in ta]
    wb = [b[s:e] for s, e in tb]
    n, m = len(wa), len(wb)
    # dp[i][j] : longueur de la plus longue suite commune de wa[i:] et wb[j:].
    dp = [[0] * (m + 1) for _ in range(n + 1)]
    for i in range(n - 1, -1, -1):
        row, below = dp[i], dp[i + 1]
        for j in range(m - 1, -1, -1):
            row[j] = below[j + 1] + 1 if wa[i] == wb[j] else max(below[j], row[j + 1])
    ma, mb = [False] * n, [False] * m
    i = j = 0
    while i < n and j < m:
        if wa[i] == wb[j]:
            ma[i] = mb[j] = True
            i += 1
            j += 1
        elif dp[i + 1][j] >= dp[i][j + 1]:
            i += 1
        else:
            j += 1

    def nonws(s: str) -> int:
        return sum(1 for ch in s if not ch.isspace())

    common = sum(nonws(w) for w, matched in zip(wa, ma) if matched)
    total = nonws(a) + nonws(b)
    if total == 0 or 5 * common < total:
        return None
    left = _ranges(a, ta, ma)
    right = _ranges(b, tb, mb)
    if not left and not right:
        return None
    return left, right


def _ranges(s: str, tokens: list[tuple[int, int]], matched: list[bool]) -> list[tuple[int, int]]:
    """Suites de morceaux non communs, réunies quand seul un espace les sépare."""
    out: list[tuple[int, int]] = []
    for (start, end), m in zip(tokens, matched):
        if m:
            continue
        if out and all(ch.isspace() for ch in s[out[-1][1]:start]):
            out[-1] = (out[-1][0], end)
        else:
            out.append((start, end))
    return out


# ------------------------------------------------------------------ #
# Texte affiché par l'application de bureau (sans gi, pour les tests)
# ------------------------------------------------------------------ #

# Gouttière d'un côté de l'affichage côte à côte (numéro et espace) et largeur minimale du code de
# chaque côté : en dessous, le diff reste en une colonne (mêmes valeurs que tui/src/ui/diff_view.rs).
SIDE_GUTTER = 6
MIN_SIDE_CODE = 40
MIN_SPLIT_COLUMNS = 2 * (SIDE_GUTTER + 1 + MIN_SIDE_CODE) + 1
# Lignes laissées au-dessus d'un bloc modifié quand on saute dessus.
CONTEXT_ABOVE = 3


def syntax_spans(model: Model, spans_fn) -> list[list[tuple[int, int, int]] | None]:
    """Coloration syntaxique de chaque ligne de code : `(début, fin, couleur)` dans son texte.
    Le côté « avant » (contexte et retraits) et le côté « après » (contexte et ajouts) de chaque
    bloc sont lus comme un texte suivi par `spans_fn(texte, chemin)` (`highlight.spans`)."""
    rows = model.rows
    out: list[list[tuple[int, int, int]] | None] = [None] * len(rows)
    i = 0
    while i < len(rows):
        if rows[i].kind not in CODE:
            i += 1
            continue
        start = i
        while i < len(rows) and rows[i].kind in CODE:
            i += 1
        file = rows[start].file
        if file is None or file >= len(model.files):
            continue
        for side in ("del", "add"):
            members = [r for r in range(start, i) if rows[r].kind in (side, "context")]
            if not members:
                continue
            offsets, pos = [], 0
            for r in members:
                offsets.append(pos)
                pos += len(rows[r].text) + 1
            found = spans_fn("\n".join(rows[r].text for r in members), model.files[file])
            if found is None:
                continue
            per = {r: [] for r in members}
            k = 0
            for s, e, color in found:
                while k + 1 < len(members) and offsets[k + 1] <= s:
                    k += 1
                j = k
                while j < len(members) and offsets[j] < e:
                    r = members[j]
                    lo, hi = max(s, offsets[j]), min(e, offsets[j] + len(rows[r].text))
                    if lo < hi:
                        per[r].append((lo - offsets[j], hi - offsets[j], color))
                    j += 1
            for r in members:
                # Le contexte garde la coloration du côté « après ».
                if rows[r].kind == side or side == "add":
                    out[r] = per[r]
    return out


_LINE_TAGS = {"file": "file", "meta": "meta", "nonewline": "meta", "hunk": "hunk"}


def _full_tag(row: Row) -> str | None:
    if row.kind == "header":
        return "commit" if row.text.startswith("commit ") else None
    return _LINE_TAGS.get(row.kind)


class _Buffer:
    """Texte et étiquettes `(début, fin, nom)` d'un tampon, ligne par ligne."""

    def __init__(self):
        self.parts: list[str] = []
        self.ranges: list[tuple[int, int, str]] = []
        self.pos = 0
        self.lines = 0

    def line(self, pieces: list[tuple[str, str | None]], tag: str | None = None) -> int:
        """Ajoute une ligne faite de `(texte, étiquette)` ; `tag` couvre toute la ligne (le fond
        de paragraphe de GTK se lit sur son premier caractère). Renvoie la position du début."""
        start = self.pos
        for text, piece_tag in pieces:
            if piece_tag and text:
                self.ranges.append((self.pos, self.pos + len(text), piece_tag))
            self.parts.append(text)
            self.pos += len(text)
        self.parts.append("\n")
        self.pos += 1
        if tag:
            self.ranges.append((start, self.pos, tag))
        self.lines += 1
        return start

    def text(self) -> str:
        return "".join(self.parts)


def _code_tags(model: Model, syntax, i: int, base: int) -> list[tuple[int, int, str]]:
    """Étiquettes du contenu de la ligne `i` placé à la position `base` : coloration, puis
    parties modifiées."""
    out = []
    for s, e, color in (syntax[i] or []) if syntax else []:
        out.append((base + s, base + e, "hl-dim" if color == DIM else f"hl-{color}"))
    em = "del-em" if model.rows[i].kind == "del" else "add-em"
    for s, e in model.emphasis[i]:
        out.append((base + s, base + e, em))
    return out


def _decor(kind: str) -> tuple[str, str, str | None]:
    """Signe, étiquette de gouttière et étiquette de ligne d'une ligne de code."""
    if kind == "del":
        return "-", "gutter-del", "del"
    if kind == "add":
        return "+", "gutter-add", "add"
    return " ", "gutter", None


def _num_width(rows: list[Row]) -> int:
    max_line = max((max(r.old or 0, r.new or 0) for r in rows), default=0)
    return max(5, len(str(max_line)))


def _number(n: int | None, width: int = 5) -> str:
    return f"{n:>{width}}" if n is not None else " " * width


def render_unified(model: Model, syntax=None):
    """Diff en une colonne : `(texte, étiquettes, débuts des blocs en numéros de ligne)`."""
    buf = _Buffer()
    block = set(change_starts(model.rows))
    num_w = _num_width(model.rows)
    starts = []
    for i, row in enumerate(model.rows):
        if i in block:
            starts.append(buf.lines)
        if row.kind in CODE:
            sign, gutter_tag, line_tag = _decor(row.kind)
            gutter = f"{_number(row.old, num_w)} {_number(row.new, num_w)} "
            start = buf.line([(gutter, gutter_tag), (sign + row.text, None)], line_tag)
            buf.ranges.extend(_code_tags(model, syntax, i, start + len(gutter) + 1))
        else:
            buf.line([(row.text, None)], _full_tag(row))
    if model.truncated:
        buf.line([(_truncated_note(model.truncated), None)], "meta")
    return buf.text(), buf.ranges, starts


def render_split(model: Model, split, syntax=None):
    """Diff côte à côte : `(texte gauche, étiquettes, texte droit, étiquettes, débuts des blocs)`.
    Les deux tampons ont le même nombre de lignes, pour défiler ensemble."""
    left, right = _Buffer(), _Buffer()
    block = set(split_change_starts(model.rows, split))
    num_w = _num_width(model.rows)

    def side(buf: _Buffer, i: int | None, old: bool):
        if i is None:
            buf.line([])
            return
        row = model.rows[i]
        sign, gutter_tag, line_tag = _decor(row.kind)
        gutter = _number(row.old if old else row.new, num_w) + " "
        start = buf.line([(gutter, gutter_tag), (sign + row.text, None)], line_tag)
        buf.ranges.extend(_code_tags(model, syntax, i, start + len(gutter) + 1))

    starts = []
    for s, entry in enumerate(split):
        if s in block:
            starts.append(left.lines)
        if entry[0] == "full":
            row = model.rows[entry[1]]
            tag = _full_tag(row)
            left.line([(row.text, None)], tag)
            # Un espace : GTK ne peint pas le fond d'une ligne vide.
            right.line([(" " if tag else "", None)], tag)
        else:
            side(left, entry[1], True)
            side(right, entry[2], False)
    if model.truncated:
        left.line([(_truncated_note(model.truncated), None)], "meta")
        right.line([(" ", None)], "meta")
    return left.text(), left.ranges, right.text(), right.ranges, starts


def _truncated_note(n: int) -> str:
    return tr("… {n} lignes supplémentaires non affichées", n=n)


def jump_target(starts: list[int], top: int, forward: bool) -> int | None:
    """Ligne à placer en haut pour voir le bloc modifié suivant (ou précédent), avec un peu de
    contexte au-dessus ; `None` s'il n'y en a pas (même calcul que `next_start` côté terminal)."""
    targets = [max(0, s - CONTEXT_ABOVE) for s in starts]
    if forward:
        return next((t for t in targets if t > top), None)
    return next((t for t in reversed(targets) if t < top), None)
