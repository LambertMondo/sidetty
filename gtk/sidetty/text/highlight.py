"""Coloration syntaxique de l'aperçu (texte brut), avec Pygments s'il est installé.

Les couleurs sont des indices de la palette du terminal (0-15) : l'aperçu suit le thème choisi
dans sidetty. Ce sont les mêmes que dans la version terminal, qui utilise le thème « ansi » de
bat (`tui/src/text/highlight.rs`), avec les commentaires en texte atténué (`DIM`) : le gris de la
palette se confond avec le fond dans certains thèmes. Ce module n'importe jamais `gi`.
"""

from __future__ import annotations

import os

# Au-delà, l'aperçu reste en texte brut.
MAX_CHARS = 200_000

# « Couleur » des commentaires : celle du texte, atténuée.
DIM = -1

try:
    from pygments.lexers import get_lexer_for_filename, guess_lexer
    from pygments.token import Comment, Generic, Keyword, Name, Number, Operator, String
    from pygments.util import ClassNotFound

    AVAILABLE = True
except ImportError:  # Pygments absent : l'aperçu reste en texte brut.
    AVAILABLE = False

if AVAILABLE:
    # Du plus précis au plus général ; `None` = couleur par défaut du texte.
    _STYLES = (
        (Comment.Preproc, None),
        (Comment, DIM),
        (String.Escape, 6),
        (String, 2),
        (Number, 3),
        (Keyword.Constant, 3),
        (Keyword, 5),
        (Operator, 5),
        (Name.Function, 4),
        (Name.Class, 3),
        (Name.Namespace, 3),
        (Name.Builtin.Pseudo, None),
        (Name.Builtin, 6),
        (Name.Tag, 1),
        (Name.Attribute, 3),
        (Generic.Heading, 4),
        (Generic.Subheading, 4),
        (Generic.Inserted, 2),
        (Generic.Deleted, 1),
    )


def color_index(ttype) -> int | None:
    """Indice de palette d'un type de jeton Pygments (`None` = couleur par défaut, `DIM` =
    couleur par défaut atténuée)."""
    for parent, index in _STYLES:
        if ttype in parent:
            return index
    return None


def _lexer_for(path: str, text: str):
    name = os.path.basename(path)
    options = {"stripnl": False, "ensurenl": False, "tabsize": 0}
    try:
        lexer = get_lexer_for_filename(name, **options)
    except ClassNotFound:
        first = text.split("\n", 1)[0]
        if not first.startswith("#!"):
            return None
        # Sans extension connue : la ligne `#!` dit le langage (`#!/bin/sh`, `#!/usr/bin/env python3`).
        lexer = guess_lexer(first, **options)
    if lexer.name in ("Text only", "Text output"):
        return None
    return lexer


def spans(text: str, path: str) -> list[tuple[int, int, int]] | None:
    """Morceaux colorés de `text` : `(début, fin, indice de palette)` en positions de caractères.

    `None` si Pygments manque, si le langage n'est pas reconnu ou si le texte est trop long :
    l'appelant affiche alors le texte brut.
    """
    if not AVAILABLE or len(text) > MAX_CHARS:
        return None
    lexer = _lexer_for(path, text)
    if lexer is None:
        return None
    out: list[tuple[int, int, int]] = []
    pos = 0
    for ttype, value in lexer.get_tokens(text):
        end = pos + len(value)
        index = color_index(ttype)
        if index is not None and value.strip():
            if out and out[-1][2] == index and out[-1][1] == pos:
                out[-1] = (out[-1][0], end, index)
            else:
                out.append((pos, end, index))
        pos = end
    return out
