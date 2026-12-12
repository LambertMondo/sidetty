"""Correspondance approximative (fuzzy) pour l'ouverture rapide de fichiers.

Algorithme (identique à tui/src/files/fuzzy.rs, arithmétique entière uniquement) :
1. `parse_query(saisie)` retire les espaces de bord ; si la fin correspond à `:N`
   (`N` entier décimal strictement positif), `N` est renvoyé comme numéro de ligne
   et retiré avant le découpage en mots. Le reste est découpé sur les espaces et
   chaque mot est normalisé par `fold`.
2. `fold` applique une correspondance 1-pour-1 en minuscules sans accents (lettres
   latines accentuées courantes + ASCII A-Z → a-z), ce qui conserve l'alignement
   des indices de caractères avec le chemin d'origine (utile pour le camelCase).
3. Chaque mot doit apparaître comme sous-suite du chemin normalisé ; si un seul mot
   échoue, le chemin est écarté. Une saisie sans mot retient tous les chemins avec
   le score 0.
4. Pour chaque mot, le score (entier) suit trois niveaux strictement ordonnés :
   - Sous-chaîne du nom de fichier (base 1 000 000) : meilleur emplacement dans le
     nom de fichier avec bonus pour nom exact (+100 000), préfixe du nom (+50 000),
     début de segment (+20 000), fin de segment (+5 000) et pénalité de position
     (-min(décalage, 10 000)).
   - Sous-chaîne du chemin complet (base 500 000) : meilleur emplacement avec bonus
     début de segment (+20 000), fin de segment (+5 000) et pénalité de position
     (-min(position, 10 000)).
   - Sous-suite non contiguë (base 100 000) : programmation dynamique sur le chemin
     complet qui maximise les caractères consécutifs (+40), les débuts de segment
     (+30, +20 supplémentaires sur le premier caractère), les caractères situés dans
     le nom de fichier (+15), et pénalise les trous (-1 par caractère sauté) ainsi que
     la position initiale (-min(pos0, 1 000)), bornée dans [-40 000, 200 000].
   Un début de segment est l'indice 0, tout caractère qui suit `/`, `_`, `-` ou `.`,
   ou une majuscule précédée d'une minuscule ou d'un chiffre (camelCase).
5. Le score total est la somme des scores de chaque mot. Départage : score décroissant,
   longueur du chemin (en caractères Unicode) croissante, ordre alphabétique croissant,
   puis indice d'origine. Au plus `MAX_RESULTS` (200) résultats.

Bibliothèque standard uniquement, sans dépendance à GTK/gi.
"""

from __future__ import annotations

from collections.abc import Sequence

MAX_RESULTS = 200

_TIER_FILENAME = 1_000_000
_TIER_PATH = 500_000
_TIER_SUBSEQ = 100_000

_BONUS_EXACT_NAME = 100_000
_BONUS_PREFIX_NAME = 50_000
_BONUS_START_BOUNDARY = 20_000
_BONUS_END_BOUNDARY = 5_000

_BONUS_CONSECUTIVE = 40
_BONUS_CHAR_BOUNDARY = 30
_BONUS_FIRST_BOUNDARY = 20
_BONUS_FILENAME_CHAR = 15
_PENALTY_GAP = 1

_MAX_POS_PENALTY = 10_000
_MAX_SUBSEQ_START_PENALTY = 1_000
_MIN_SUBSEQ_BONUS = -40_000
_MAX_SUBSEQ_BONUS = 200_000
_NEG_INF = -1_000_000_000_000_000
_HALF_NEG_INF = _NEG_INF // 2

_SEPS = frozenset(("/", "_", "-", "."))
_FOLD_TABLE = str.maketrans(
    "àáâãäåÀÁÂÃÄÅèéêëÈÉÊËìíîïÌÍÎÏòóôõöÒÓÔÕÖùúûüÙÚÛÜçÇñÑýÿÝŸABCDEFGHIJKLMNOPQRSTUVWXYZ",
    "aaaaaaaaaaaaeeeeeeeeiiiiiiiioooooooooouuuuuuuuccnnyyyyabcdefghijklmnopqrstuvwxyz",
)


def fold(text: str) -> str:
    """Sans accents, en minuscules, avec conservation stricte des indices de caractères."""
    return text.translate(_FOLD_TABLE)


def parse_query(query: str) -> tuple[list[str], int | None]:
    """Découpe la saisie en mots normalisés et extrait un suffixe `:N` éventuel (ligne >= 1)."""
    trimmed = query.strip()
    rest = trimmed
    line: int | None = None
    colon = trimmed.rfind(":")
    if colon != -1:
        tail = trimmed[colon + 1 :]
        if tail and tail.isascii() and tail.isdigit():
            val = int(tail)
            if 1 <= val <= (1 << 63) - 1:
                rest = trimmed[:colon]
                line = val
    words = [w for w in (fold(tok) for tok in rest.split()) if w]
    return words, line


def _compute_boundaries(orig: str) -> list[bool]:
    out: list[bool] = []
    for i, c in enumerate(orig):
        if i == 0:
            out.append(True)
        else:
            prev = orig[i - 1]
            is_b = (
                prev in _SEPS
                or (c.isupper() and (prev.islower() or (prev.isascii() and prev.isdigit())))
            )
            out.append(is_b)
    return out


def _is_subsequence(word: str, target: str) -> bool:
    pos = 0
    for ch in word:
        found = target.find(ch, pos)
        if found == -1:
            return False
        pos = found + 1
    return True


def _subseq_dp(word: str, target: str, filename_start: int, boundaries: list[bool]) -> int:
    wlen = len(word)
    m = len(target)
    w0 = word[0]
    prev = [
        (
            (_BONUS_CHAR_BOUNDARY + _BONUS_FIRST_BOUNDARY if boundaries[i] else 0)
            + (_BONUS_FILENAME_CHAR if i >= filename_start else 0)
            - min(i, _MAX_SUBSEQ_START_PENALTY)
        )
        if target[i] == w0
        else _NEG_INF
        for i in range(m)
    ]
    for k in range(1, wlen):
        curr = [_NEG_INF] * m
        best_non_consec = _NEG_INF
        wc = word[k]
        for i in range(k, m):
            if best_non_consec > _HALF_NEG_INF:
                best_non_consec -= _PENALTY_GAP
            if i >= 2 and prev[i - 2] > _HALF_NEG_INF:
                cand = prev[i - 2] - _PENALTY_GAP
                if cand > best_non_consec:
                    best_non_consec = cand
            if target[i] == wc:
                b = (_BONUS_CHAR_BOUNDARY if boundaries[i] else 0) + (
                    _BONUS_FILENAME_CHAR if i >= filename_start else 0
                )
                best = _NEG_INF
                if prev[i - 1] > _HALF_NEG_INF:
                    best = prev[i - 1] + _BONUS_CONSECUTIVE + b
                if best_non_consec > _HALF_NEG_INF:
                    nc = best_non_consec + b
                    if nc > best:
                        best = nc
                curr[i] = best
        prev = curr
    return max(prev) if prev else _NEG_INF


def _score_word(
    word: str,
    orig: str,
    folded: str,
    filename_start: int,
    boundaries: list[bool],
) -> int | None:
    wlen = len(word)
    if wlen == 0:
        return 0
    n = len(folded)
    if wlen > n:
        return None

    # 1. Sous-chaîne du nom de fichier.
    fname_len = n - filename_start
    if wlen <= fname_len:
        best: int | None = None
        start = filename_start
        while True:
            pos = folded.find(word, start)
            if pos == -1:
                break
            s = _TIER_FILENAME
            if pos == filename_start and wlen == fname_len:
                s += _BONUS_EXACT_NAME
            if pos == filename_start:
                s += _BONUS_PREFIX_NAME
            if boundaries[pos]:
                s += _BONUS_START_BOUNDARY
            if pos + wlen == n or orig[pos + wlen] in _SEPS:
                s += _BONUS_END_BOUNDARY
            s -= min(pos - filename_start, _MAX_POS_PENALTY)
            if best is None or s > best:
                best = s
            start = pos + 1
        if best is not None:
            return best

    # 2. Sous-chaîne du chemin complet.
    best = None
    start = 0
    while True:
        pos = folded.find(word, start)
        if pos == -1:
            break
        s = _TIER_PATH
        if boundaries[pos]:
            s += _BONUS_START_BOUNDARY
        if pos + wlen == n or orig[pos + wlen] in _SEPS:
            s += _BONUS_END_BOUNDARY
        s -= min(pos, _MAX_POS_PENALTY)
        if best is None or s > best:
            best = s
        start = pos + 1
    if best is not None:
        return best

    # 3. Sous-suite sur le chemin complet.
    if not _is_subsequence(word, folded):
        return None
    raw_bonus = _subseq_dp(word, folded, filename_start, boundaries)
    bonus = max(_MIN_SUBSEQ_BONUS, min(_MAX_SUBSEQ_BONUS, raw_bonus))
    return _TIER_SUBSEQ + bonus


def rank(query: str, paths: Sequence[str], limit: int = MAX_RESULTS) -> list[int]:
    """Classe les chemins correspondant à `query` et renvoie leurs indices dans `paths`
    (au plus `min(limit, MAX_RESULTS)` éléments)."""
    cap = min(limit, MAX_RESULTS)
    if cap <= 0 or not paths:
        return []
    words, _ = parse_query(query)

    scored: list[tuple[int, int, str, int]] = []
    for idx, path in enumerate(paths):
        char_len = len(path)
        if not words:
            scored.append((0, char_len, path, idx))
            continue
        folded = fold(path)
        slash = folded.rfind("/")
        filename_start = slash + 1 if slash != -1 else 0
        boundaries = _compute_boundaries(path)
        total = 0
        ok = True
        for w in words:
            ws = _score_word(w, path, folded, filename_start, boundaries)
            if ws is None:
                ok = False
                break
            total += ws
        if ok:
            scored.append((-total, char_len, path, idx))

    scored.sort()
    return [item[3] for item in scored[:cap]]
