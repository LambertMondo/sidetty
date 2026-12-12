"""Analyseur Markdown (CommonMark + extensions GFM) vers le modèle commun.

Bibliothèque standard uniquement, sans dépendance à GTK/gi.
"""

from __future__ import annotations

import html.entities
import re
import unicodedata
from dataclasses import dataclass, field

# Ponctuation ASCII échappable par « \ » en CommonMark.
ASCII_PUNCT = set("!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~")

# Entités HTML avec point-virgule obligatoire (CommonMark §2.5).
_ENTITY_RE = re.compile(r"&(?:#([0-9]{1,7})|#[xX]([0-9a-fA-F]{1,6})|([a-zA-Z][a-zA-Z0-9]{1,31}));")
_BACKSLASH_ESC_RE = re.compile(r"\\([!\"#$%&'()*+,\-./:;<=>?@\[\\\]^_`{|}~])")

# Motifs de blocs.
_ATX_RE = re.compile(r"^[ ]{0,3}(#{1,6})(?:[ \t]+(.*?))?[ \t]*$")
_SETEXT_RE = re.compile(r"^[ ]{0,3}(=+|-+)[ \t]*$")
_RULE_RE = re.compile(r"^[ ]{0,3}(?:(\*[ \t]*){3,}|(-[ \t]*){3,}|(_[ \t]*){3,})$")
_FENCE_OPEN_RE = re.compile(r"^([ ]{0,3})(`{3,}|~{3,})(.*)$")
_UL_RE = re.compile(r"^([ ]{0,3})([-*+])(?:([ \t]+)(.*)|[ \t]*)$")
_OL_RE = re.compile(r"^([ ]{0,3})(\d{1,9})([.)])(?:([ \t]+)(.*)|[ \t]*)$")
_QUOTE_RE = re.compile(r"^[ ]{0,3}> ?(.*)$")
# Blocs HTML : les sept conditions de début de CommonMark (§4.6).
_HTML1_RE = re.compile(r"^[ ]{0,3}<(?:script|pre|style|textarea)(?:[ \t>]|$)", re.IGNORECASE)
_HTML1_END_RE = re.compile(r"</(?:script|pre|style|textarea)>", re.IGNORECASE)
_HTML6_RE = re.compile(r"^[ ]{0,3}</?([a-zA-Z][a-zA-Z0-9-]*)(?:[ \t]|/?>|$)")
_HTML7_RE = re.compile(
    r"^[ ]{0,3}(?:<([a-zA-Z][a-zA-Z0-9-]*)(?:[ \t]+[a-zA-Z_:][a-zA-Z0-9_.:-]*"
    r"(?:[ \t]*=[ \t]*(?:[^ \t\"'=<>`]+|'[^']*'|\"[^\"]*\"))?)*[ \t]*/?>"
    r"|</([a-zA-Z][a-zA-Z0-9-]*)[ \t]*>)[ \t]*$"
)
_HTML_BLOCK_TAGS = frozenset(
    "address article aside base basefont blockquote body caption center col colgroup dd details dialog dir div dl dt "
    "fieldset figcaption figure footer form frame frameset h1 h2 h3 h4 h5 h6 head header hr html iframe legend li link "
    "main menu menuitem nav noframes ol optgroup option p param search section summary table tbody td tfoot th thead "
    "title tr track ul".split()
)
_HTML_RAW_TAGS = frozenset(("script", "pre", "style", "textarea"))
_TABLE_SEP_CELL_RE = re.compile(r"^[ \t]*(:?)-+(:?)[ \t]*$")
_TASK_RE = re.compile(r"^\[([ xX])\](?:[ \t]+|$)")

# Motifs en ligne.
_AUTOLINK_URI_RE = re.compile(r"^<([a-zA-Z][a-zA-Z0-9+.\-]{1,31}:[^\s<>]*)>")
_AUTOLINK_EMAIL_RE = re.compile(
    r"^<([a-zA-Z0-9.!#$%&'*+/=?^_`{|}~-]+@[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?"
    r"(?:\.[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)*)>"
)
_INLINE_HTML_RE = re.compile(
    r"^(?:<!--[\s\S]*?-->|<\?[\s\S]*?\?>|<!\[CDATA\[[\s\S]*?\]\]>|"
    r"<![A-Za-z][^>]*>|"
    r"</[a-zA-Z][a-zA-Z0-9-]*[ \t\n]*>|"
    r"<[a-zA-Z][a-zA-Z0-9-]*(?:[ \t\n]+[a-zA-Z_:][a-zA-Z0-9_.:-]*(?:[ \t\n]*=[ \t\n]*(?:[^ \t\n\"'=<>`]+|'[^']*'|\"[^\"]*\"))?)*[ \t\n]*/?>)"
)

_UNICODE_PUNCT_CATS = {"Pc", "Pd", "Pe", "Pf", "Pi", "Po", "Ps", "Sc", "Sk", "Sm", "So"}


def _is_punct(ch: str) -> bool:
    if not ch:
        return False
    if ch in ASCII_PUNCT:
        return True
    return unicodedata.category(ch) in _UNICODE_PUNCT_CATS


def _is_ws(ch: str) -> bool:
    return not ch or ch.isspace()


def _decode_entity(match: re.Match) -> str:
    dec, hx, named = match.group(1), match.group(2), match.group(3)
    if dec is not None:
        cp = int(dec)
        return "\ufffd" if cp == 0 or cp > 0x10FFFF or 0xD800 <= cp <= 0xDFFF else chr(cp)
    if hx is not None:
        cp = int(hx, 16)
        return "\ufffd" if cp == 0 or cp > 0x10FFFF or 0xD800 <= cp <= 0xDFFF else chr(cp)
    val = html.entities.html5.get(named + ";")
    return val if val is not None else match.group(0)


def _unescape_and_entities(text: str) -> str:
    out = []
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        if ch == "\\" and i + 1 < n and text[i + 1] in ASCII_PUNCT:
            out.append(text[i + 1])
            i += 2
        elif ch == "&":
            m = _ENTITY_RE.match(text, i)
            if m:
                out.append(_decode_entity(m))
                i = m.end()
            else:
                out.append(ch)
                i += 1
        else:
            out.append(ch)
            i += 1
    return "".join(out)


def _norm_label(label: str) -> str:
    return re.sub(r"[ \t\n]+", " ", label.strip()).casefold()


def _expand_leading_tabs(line: str) -> str:
    """Remplace les tabulations en début de ligne selon les arrêts de 4 colonnes."""
    col = 0
    i = 0
    out = []
    while i < len(line):
        ch = line[i]
        if ch == " ":
            out.append(" ")
            col += 1
            i += 1
        elif ch == "\t":
            spaces = 4 - (col % 4)
            out.append(" " * spaces)
            col += spaces
            i += 1
        else:
            out.append(line[i:])
            break
    return "".join(out)


def _leading_spaces(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def _strip_indent(line: str, count: int) -> str:
    if count == 0:
        # Rien à retirer : le contenu (tabulations comprises) reste tel quel.
        return line
    expanded = _expand_leading_tabs(line)
    removed = 0
    while removed < count and removed < len(expanded) and expanded[removed] == " ":
        removed += 1
    return expanded[removed:]


def _strip_atx_closing(text: str) -> str:
    s = text.rstrip(" \t")
    if not s:
        return ""
    stripped = s.rstrip("#")
    if stripped == "":
        return ""
    if len(stripped) < len(s) and stripped[-1] in " \t":
        return stripped.rstrip(" \t")
    return s


# --------------------------------------------------------------------------- #
# Définitions de liens de référence ([ref]: url "titre")
# --------------------------------------------------------------------------- #


def _parse_link_dest(s: str, pos: int) -> tuple[str, int] | None:
    n = len(s)
    while pos < n and s[pos] in " \t":
        pos += 1
    if pos >= n:
        return None
    if s[pos] == "<":
        pos += 1
        start = pos
        while pos < n:
            if s[pos] == "\\" and pos + 1 < n and s[pos + 1] in ASCII_PUNCT:
                pos += 2
                continue
            if s[pos] == "\n" or s[pos] == "<":
                return None
            if s[pos] == ">":
                return _unescape_and_entities(s[start:pos]), pos + 1
            pos += 1
        return None
    start = pos
    parens = 0
    while pos < n:
        ch = s[pos]
        if ch in " \t\n" or ord(ch) < 0x20:
            break
        if ch == "\\" and pos + 1 < n and s[pos + 1] in ASCII_PUNCT:
            pos += 2
            continue
        if ch == "(":
            parens += 1
        elif ch == ")":
            if parens == 0:
                break
            parens -= 1
        pos += 1
    if pos == start or parens != 0:
        return None
    return _unescape_and_entities(s[start:pos]), pos


def _try_parse_ref_def(lines: list[str], start: int) -> tuple[str, str, int] | None:
    """Tente d'analyser une définition `[label]: url ["titre"]` à partir de `start`."""
    line = lines[start]
    indent = _leading_spaces(line)
    if indent > 3 or not line[indent:].startswith("["):
        return None
    # Cherche la fin du libellé (au plus 3 lignes pour rester borné).
    chunk = "\n".join(lines[start : min(len(lines), start + 5)])
    i = indent + 1
    n = len(chunk)
    label_chars = []
    while i < n:
        ch = chunk[i]
        if ch == "\\" and i + 1 < n and chunk[i + 1] in ASCII_PUNCT:
            label_chars.append(ch)
            label_chars.append(chunk[i + 1])
            i += 2
            continue
        if ch == "[":
            return None
        if ch == "]":
            break
        label_chars.append(ch)
        i += 1
    else:
        return None
    label_raw = "".join(label_chars)
    if not label_raw.strip():
        return None
    i += 1
    if i >= n or chunk[i] != ":":
        return None
    i += 1
    # Saute espaces et éventuellement un seul saut de ligne.
    seen_nl = False
    while i < n and chunk[i] in " \t\n":
        if chunk[i] == "\n":
            if seen_nl:
                return None
            seen_nl = True
        i += 1
    dest_res = _parse_link_dest(chunk, i)
    if dest_res is None:
        return None
    dest, pos = dest_res
    # Fin de la ligne après la destination.
    after_dest_pos = pos
    while pos < n and chunk[pos] in " \t":
        pos += 1
    has_sep = pos > after_dest_pos or (pos < n and chunk[pos] == "\n")
    end_of_dest_line = chunk.find("\n", after_dest_pos)
    if end_of_dest_line == -1:
        end_of_dest_line = n
    # Vérifie un éventuel titre sur la même ligne ou la suivante.
    consumed_pos = None
    if pos == n or chunk[pos] == "\n":
        consumed_pos = pos
    if has_sep:
        tpos = pos
        if tpos < n and chunk[tpos] == "\n":
            tpos += 1
            while tpos < n and chunk[tpos] in " \t":
                tpos += 1
        if tpos < n and chunk[tpos] in ('"', "'", "("):
            opener = chunk[tpos]
            closer = ")" if opener == "(" else opener
            j = tpos + 1
            while j < n:
                if chunk[j] == "\\" and j + 1 < n and chunk[j + 1] in ASCII_PUNCT:
                    j += 2
                    continue
                if chunk[j] == closer:
                    k = j + 1
                    while k < n and chunk[k] in " \t":
                        k += 1
                    if k == n or chunk[k] == "\n":
                        consumed_pos = k
                    break
                if chunk[j] == "\n" and j + 1 < n and chunk[j + 1] == "\n":
                    break
                j += 1
    if consumed_pos is None:
        return None
    consumed_lines = chunk[:consumed_pos].count("\n") + 1
    return _norm_label(label_raw), dest, start + consumed_lines


# --------------------------------------------------------------------------- #
# Tables GFM
# --------------------------------------------------------------------------- #


def _split_table_row(line: str) -> list[str]:
    s = line.strip()
    if s.startswith("|"):
        s = s[1:]
    if s.endswith("|"):
        # Vérifie que le | final n'est pas échappé (nombre pair de \ devant).
        bs = 0
        k = len(s) - 2
        while k >= 0 and s[k] == "\\":
            bs += 1
            k -= 1
        if bs % 2 == 0:
            s = s[:-1]
    cells = []
    cur = []
    i = 0
    n = len(s)
    while i < n:
        if s[i] == "\\" and i + 1 < n and s[i + 1] == "|":
            cur.append("|")
            i += 2
        elif s[i] == "|":
            cells.append("".join(cur).strip())
            cur = []
            i += 1
        else:
            cur.append(s[i])
            i += 1
    cells.append("".join(cur).strip())
    return cells


def _parse_table_delimiter(line: str) -> list[str] | None:
    if "|" not in line and "-" not in line:
        return None
    raw_cells = _split_table_row(line)
    if not raw_cells:
        return None
    aligns = []
    for cell in raw_cells:
        m = _TABLE_SEP_CELL_RE.match(cell)
        if not m:
            return None
        left, right = bool(m.group(1)), bool(m.group(2))
        if left and right:
            aligns.append("center")
        elif left:
            aligns.append("left")
        elif right:
            aligns.append("right")
        else:
            aligns.append("none")
    return aligns


# --------------------------------------------------------------------------- #
# Phase 1 : analyse des blocs
# --------------------------------------------------------------------------- #


def _is_fence_open(line: str) -> tuple[int, str, int, str] | None:
    m = _FENCE_OPEN_RE.match(line)
    if not m:
        return None
    indent = len(m.group(1))
    fence = m.group(2)
    info = m.group(3)
    if fence[0] == "`" and "`" in info:
        return None
    return indent, fence[0], len(fence), info.strip()


def _is_fence_close(line: str, ch: str, min_len: int) -> bool:
    indent = _leading_spaces(line)
    if indent > 3:
        return False
    rest = line[indent:].rstrip(" \t")
    return len(rest) >= min_len and all(c == ch for c in rest)


def _match_list_marker(line: str) -> tuple[bool, int, str, int, int, str] | None:
    """Renvoie (ordered, start, delim, indent, content_indent, first_line) ou None."""
    expanded = _expand_leading_tabs(line)
    m = _UL_RE.match(expanded)
    if m:
        indent = len(m.group(1))
        delim = m.group(2)
        spaces = m.group(3) or ""
        rest = m.group(4) or ""
        if not rest.strip():
            content_indent = indent + 2
        elif len(spaces) > 4:
            content_indent = indent + 2
            rest = spaces[1:] + rest
        else:
            content_indent = indent + 1 + len(spaces)
        return False, 1, delim, indent, content_indent, rest
    m = _OL_RE.match(expanded)
    if m:
        indent = len(m.group(1))
        num_str = m.group(2)
        delim = m.group(3)
        spaces = m.group(4) or ""
        rest = m.group(5) or ""
        marker_len = len(num_str) + 1
        if not rest.strip():
            content_indent = indent + marker_len + 1
        elif len(spaces) > 4:
            content_indent = indent + marker_len + 1
            rest = spaces[1:] + rest
        else:
            content_indent = indent + marker_len + len(spaces)
        return True, int(num_str), delim, indent, content_indent, rest
    return None


def _html_block_start(line: str, in_paragraph: bool = False) -> int | None:
    """Type (1 à 7) du bloc HTML qui commence à cette ligne, ou `None`.

    Le type 7 (balise complète seule sur sa ligne) n'interrompt pas un paragraphe.
    """
    if _leading_spaces(line) > 3:
        return None
    body = line.lstrip(" ")
    if not body.startswith("<"):
        return None
    if _HTML1_RE.match(line):
        return 1
    if body.startswith("<!--"):
        return 2
    if body.startswith("<?"):
        return 3
    if body.startswith("<![CDATA["):
        return 5
    if len(body) > 2 and body[1] == "!" and body[2].isascii() and body[2].isalpha():
        return 4
    m6 = _HTML6_RE.match(line)
    if m6 and m6.group(1).lower() in _HTML_BLOCK_TAGS:
        return 6
    if not in_paragraph:
        m7 = _HTML7_RE.match(line)
        if m7 and (m7.group(1) or m7.group(2) or "").lower() not in _HTML_RAW_TAGS:
            return 7
    return None


def _html_block_ends(kind: int, line: str) -> bool:
    """Condition de fin des types 1 à 5 (la ligne qui la remplit fait partie du bloc)."""
    if kind == 1:
        return _HTML1_END_RE.search(line) is not None
    return {2: "-->", 3: "?>", 4: ">", 5: "]]>"}[kind] in line


def _starts_block(line: str, in_paragraph: bool = False) -> bool:
    if not line.strip():
        return True
    if _ATX_RE.match(line):
        return True
    if _RULE_RE.match(line):
        return True
    if _is_fence_open(line) is not None:
        return True
    if _QUOTE_RE.match(line):
        return True
    if _html_block_start(line, in_paragraph) is not None:
        return True
    lm = _match_list_marker(line)
    if lm is not None:
        ordered, start, _delim, _indent, _ci, rest = lm
        if in_paragraph:
            # En CommonMark, une liste vide ou numérotée != 1 n'interrompt pas un paragraphe.
            if not rest.strip():
                return False
            if ordered and start != 1:
                return False
        return True
    return False


def _parse_blocks(lines: list[str], refs: dict[str, str], allow_frontmatter: bool = False) -> list[dict]:
    blocks: list[dict] = []
    i = 0
    n = len(lines)

    # Métadonnées YAML uniquement en toute première ligne du document.
    if allow_frontmatter and n >= 2 and lines[0].rstrip(" \t") == "---":
        end_idx = None
        for j in range(1, n):
            stripped = lines[j].rstrip(" \t")
            if stripped in ("---", "..."):
                end_idx = j
                break
        if end_idx is not None:
            fm_text = "\n".join(lines[1:end_idx])
            blocks.append({"type": "frontmatter", "text": fm_text})
            i = end_idx + 1

    while i < n:
        line = lines[i]
        if not line.strip():
            i += 1
            continue

        # 1. Bloc de code indenté (4 espaces ou tabulation).
        expanded = _expand_leading_tabs(line)
        if _leading_spaces(expanded) >= 4:
            code_lines = []
            while i < n:
                exp = _expand_leading_tabs(lines[i])
                if not exp.strip():
                    code_lines.append("")
                    i += 1
                elif _leading_spaces(exp) >= 4:
                    code_lines.append(exp[4:])
                    i += 1
                else:
                    break
            while code_lines and code_lines[-1] == "":
                code_lines.pop()
            blocks.append({"type": "code", "lang": "", "text": "\n".join(code_lines)})
            continue

        # 2. Bloc de code à barrière (``` ou ~~~).
        fence = _is_fence_open(line)
        if fence is not None:
            indent, fch, flen, info = fence
            lang = _unescape_and_entities(info.split()[0]) if info else ""
            i += 1
            code_lines = []
            while i < n:
                if _is_fence_close(lines[i], fch, flen):
                    i += 1
                    break
                code_lines.append(_strip_indent(lines[i], indent))
                i += 1
            blocks.append({"type": "code", "lang": lang, "text": "\n".join(code_lines)})
            continue

        # 3. Titre ATX.
        m_atx = _ATX_RE.match(line)
        if m_atx:
            level = len(m_atx.group(1))
            raw = _strip_atx_closing(m_atx.group(2) or "")
            blocks.append({"type": "heading", "level": level, "_raw": raw})
            i += 1
            continue

        # 4. Séparateur (avant la liste pour que `* * *` ou `- - -` soit bien un séparateur).
        if _RULE_RE.match(line):
            blocks.append({"type": "rule"})
            i += 1
            continue

        # 5. Citation.
        m_quote = _QUOTE_RE.match(line)
        if m_quote:
            inner: list[str] = []
            while i < n:
                mq = _QUOTE_RE.match(lines[i])
                if mq:
                    inner.append(mq.group(1))
                    i += 1
                elif (
                    inner
                    and inner[-1].strip()
                    and not _starts_block(lines[i], in_paragraph=True)
                    and not _SETEXT_RE.match(lines[i])
                ):
                    # Continuation paresseuse simple d'un paragraphe dans la citation.
                    inner.append(lines[i].lstrip(" "))
                    i += 1
                else:
                    break
            blocks.append({"type": "quote", "blocks": _parse_blocks(inner, refs, allow_frontmatter=False)})
            continue

        # 6. Liste (à puces ou numérotée).
        lm = _match_list_marker(line)
        if lm is not None:
            ordered, start_num, delim, _indent, _ci, _rest = lm
            raw_items: list[tuple[list[str], bool]] = []  # (lignes de l'item, ligne vide après)
            loose = False
            while i < n:
                cur_lm = _match_list_marker(lines[i])
                if cur_lm is None or cur_lm[0] != ordered or cur_lm[2] != delim or _RULE_RE.match(lines[i]):
                    break
                content_indent = cur_lm[4]
                item_lines = [cur_lm[5]]
                i += 1
                had_blank = False
                while i < n:
                    nxt = lines[i]
                    if not nxt.strip():
                        # Regarde si l'élément ou la liste continue après les lignes vides.
                        j = i
                        while j < n and not lines[j].strip():
                            j += 1
                        if j >= n:
                            i = j
                            break
                        nxt_exp = _expand_leading_tabs(lines[j])
                        if _leading_spaces(nxt_exp) >= content_indent:
                            item_lines.extend([""] * (j - i))
                            had_blank = True
                            i = j
                            continue
                        nxt_lm = _match_list_marker(lines[j])
                        if nxt_lm is not None and nxt_lm[0] == ordered and nxt_lm[2] == delim and not _RULE_RE.match(lines[j]):
                            loose = True
                            i = j
                            break
                        i = j
                        break
                    nxt_exp = _expand_leading_tabs(nxt)
                    nxt_same = _match_list_marker(nxt)
                    if _leading_spaces(nxt_exp) >= content_indent:
                        item_lines.append(_strip_indent(nxt, content_indent))
                        i += 1
                    elif (
                        (nxt_same is not None and nxt_same[0] == ordered and nxt_same[2] == delim)
                        or _RULE_RE.match(nxt)
                        or _starts_block(nxt, in_paragraph=True)
                    ):
                        break
                    else:
                        # Continuation paresseuse d'un paragraphe de l'élément.
                        if item_lines and item_lines[-1].strip():
                            item_lines.append(nxt.lstrip(" "))
                            i += 1
                        else:
                            break
                if had_blank:
                    loose = True
                raw_items.append((item_lines, had_blank))

            items = []
            for item_lines, _ in raw_items:
                item_blocks = _parse_blocks(item_lines, refs, allow_frontmatter=False)
                # Si l'item contient une ligne vide entre deux blocs directs, la liste est aérée.
                checked = None
                if item_blocks and item_blocks[0]["type"] == "paragraph":
                    raw_p = item_blocks[0]["_raw"]
                    tm = _TASK_RE.match(raw_p)
                    if tm:
                        checked = tm.group(1) in ("x", "X")
                        item_blocks[0]["_raw"] = raw_p[tm.end() :]
                entry: dict = {}
                if checked is not None:
                    entry["checked"] = checked
                entry["blocks"] = item_blocks
                items.append(entry)
            node: dict = {"type": "list", "ordered": ordered, "tight": not loose, "items": items}
            if ordered:
                node["start"] = start_num
            blocks.append(node)
            continue

        # 7. Bloc HTML (types 1 à 5 : jusqu'à leur marque de fin ; 6 et 7 : jusqu'à la ligne vide).
        html_kind = _html_block_start(line)
        if html_kind is not None:
            # Comme pulldown-cmark : le retrait de la première ligne n'est pas conservé.
            html_lines = [line.lstrip(" ")]
            i += 1
            if html_kind <= 5:
                if not _html_block_ends(html_kind, line):
                    while i < n:
                        html_lines.append(lines[i])
                        i += 1
                        if _html_block_ends(html_kind, lines[i - 1]):
                            break
            else:
                while i < n and lines[i].strip():
                    html_lines.append(lines[i])
                    i += 1
            blocks.append({"type": "html", "text": "\n".join(html_lines)})
            continue

        # 8. Définition de lien de référence.
        ref_def = _try_parse_ref_def(lines, i)
        if ref_def is not None:
            label, dest, next_i = ref_def
            if label not in refs:
                refs[label] = dest
            i = next_i
            continue

        # 9. Table GFM (ligne d'en-tête + ligne d'alignement).
        if i + 1 < n and "|" in line:
            aligns = _parse_table_delimiter(lines[i + 1])
            if aligns is not None:
                head_raw = _split_table_row(line)
                if len(head_raw) == len(aligns):
                    i += 2
                    body_raw: list[list[str]] = []
                    ncols = len(aligns)
                    while i < n and lines[i].strip():
                        if _starts_block(lines[i], in_paragraph=True):
                            break
                        row_cells = _split_table_row(lines[i])
                        if len(row_cells) < ncols:
                            row_cells.extend([""] * (ncols - len(row_cells)))
                        elif len(row_cells) > ncols:
                            row_cells = row_cells[:ncols]
                        body_raw.append(row_cells)
                        i += 1
                    blocks.append({"type": "table", "align": aligns, "_head": head_raw, "_rows": body_raw})
                    continue

        # 10. Paragraphe (ou titre Setext si suivi d'une ligne === / ---).
        para_lines = [line.lstrip(" ")]
        i += 1
        setext_level = None
        while i < n and lines[i].strip():
            ms = _SETEXT_RE.match(lines[i])
            if ms:
                setext_level = 1 if ms.group(1)[0] == "=" else 2
                i += 1
                break
            if _starts_block(lines[i], in_paragraph=True):
                break
            # Une table peut interrompre un paragraphe si la ligne suivante est un délimiteur de table.
            if i + 1 < n and "|" in lines[i]:
                al = _parse_table_delimiter(lines[i + 1])
                if al is not None and len(_split_table_row(lines[i])) == len(al):
                    break
            para_lines.append(lines[i].lstrip(" "))
            i += 1
        raw_text = "\n".join(para_lines).rstrip(" \t")
        if setext_level is not None:
            blocks.append({"type": "heading", "level": setext_level, "_raw": raw_text})
        else:
            blocks.append({"type": "paragraph", "_raw": raw_text})

    return blocks


# --------------------------------------------------------------------------- #
# Phase 2 : analyse en ligne (algorithme des délimiteurs CommonMark)
# --------------------------------------------------------------------------- #


@dataclass
class _Node:
    kind: str  # text | code | html | image | raw_delim | open_bracket | emph | strong | strike | link
    text: str = ""
    url: str = ""
    children: list[_Node] = field(default_factory=list)


@dataclass
class _Delim:
    ch: str  # *, _, ~
    count: int
    orig: int
    can_open: bool
    can_close: bool
    node_idx: int


@dataclass
class _Bracket:
    is_image: bool
    node_idx: int
    delim_idx: int
    active: bool = True
    # Position dans le texte source juste après `[` : l'étiquette d'une référence
    # réduite ou raccourcie est le texte brut entre les crochets (backticks compris).
    start: int = 0


def _parse_inline_dest_and_title(s: str, pos: int) -> tuple[str, int] | None:
    """Analyse `(url "titre")` à partir de `(` ; renvoie (url, pos après `)`)."""
    n = len(s)
    if pos >= n or s[pos] != "(":
        return None
    pos += 1
    while pos < n and s[pos] in " \t\n":
        pos += 1
    if pos < n and s[pos] == ")":
        return "", pos + 1
    dest_res = _parse_link_dest(s, pos)
    if dest_res is None:
        return None
    dest, pos = dest_res
    while pos < n and s[pos] in " \t\n":
        pos += 1
    if pos < n and s[pos] in ('"', "'", "("):
        opener = s[pos]
        closer = ")" if opener == "(" else opener
        pos += 1
        while pos < n:
            if s[pos] == "\\" and pos + 1 < n and s[pos + 1] in ASCII_PUNCT:
                pos += 2
                continue
            if s[pos] == closer:
                pos += 1
                break
            pos += 1
        else:
            return None
        while pos < n and s[pos] in " \t\n":
            pos += 1
    if pos < n and s[pos] == ")":
        return dest, pos + 1
    return None


def _parse_ref_bracket(s: str, pos: int) -> tuple[str, int] | None:
    """Analyse `[label]` à partir de `[` ; renvoie (label brut, pos après `]`)."""
    n = len(s)
    if pos >= n or s[pos] != "[":
        return None
    i = pos + 1
    out = []
    while i < n:
        ch = s[i]
        if ch == "\\" and i + 1 < n and s[i + 1] in ASCII_PUNCT:
            out.append(ch)
            out.append(s[i + 1])
            i += 2
            continue
        if ch == "[":
            return None
        if ch == "]":
            return "".join(out), i + 1
        out.append(ch)
        i += 1
    return None


def _remove_delims(
    delims: list[_Delim],
    openers_bottom: dict[tuple[str, int, bool], int],
    start: int,
    end: int,
) -> None:
    if start >= end:
        return
    del delims[start:end]
    removed = end - start
    for k, b in openers_bottom.items():
        if b >= end:
            openers_bottom[k] = b - removed
        elif b > start:
            openers_bottom[k] = start


def _process_emphasis(nodes: list[_Node | None], delims: list[_Delim], stack_bottom: int = 0) -> None:
    openers_bottom: dict[tuple[str, int, bool], int] = {}
    closer_i = stack_bottom
    while closer_i < len(delims):
        closer = delims[closer_i]
        if not closer.can_close or closer.count == 0:
            closer_i += 1
            continue
        key = (closer.ch, closer.orig % 3, closer.can_open)
        bottom = openers_bottom.get(key, stack_bottom)
        opener_i = closer_i - 1
        found = False
        while opener_i >= bottom:
            opener = delims[opener_i]
            if opener.ch == closer.ch and opener.can_open and opener.count > 0:
                if closer.ch == "~":
                    # GFM barré : 1 ou 2 tildes de longueur identique.
                    if opener.orig == closer.orig and opener.orig <= 2:
                        found = True
                        break
                else:
                    # Règle CommonMark du multiple de 3 quand un délimiteur peut ouvrir et fermer.
                    if (opener.can_close or closer.can_open) and closer.orig % 3 != 0 and (opener.orig + closer.orig) % 3 == 0:
                        opener_i -= 1
                        continue
                    found = True
                    break
            opener_i -= 1

        if not found:
            openers_bottom[key] = closer_i
            if not closer.can_open:
                _remove_delims(delims, openers_bottom, closer_i, closer_i + 1)
            else:
                closer_i += 1
            continue

        opener = delims[opener_i]
        if closer.ch == "~":
            use = opener.count
            kind = "strike"
        elif opener.count >= 2 and closer.count >= 2:
            use = 2
            kind = "strong"
        else:
            use = 1
            kind = "emph"

        opener.count -= use
        closer.count -= use
        onode = nodes[opener.node_idx]
        cnode = nodes[closer.node_idx]
        assert onode is not None and cnode is not None
        onode.text = onode.text[use:]
        cnode.text = cnode.text[use:]

        # Extrait les nœuds entre opener et closer dans un nouveau nœud de style.
        inner: list[_Node] = []
        for k in range(opener.node_idx + 1, closer.node_idx):
            nd = nodes[k]
            if nd is not None:
                inner.append(nd)
                nodes[k] = None
        wrapper = _Node(kind=kind, children=inner)
        # Place le wrapper juste après l'opener.
        nodes[opener.node_idx + 1 : opener.node_idx + 1] = [wrapper]
        # Décale les indices des délimiteurs situés après opener.node_idx.
        for d in delims[opener_i + 1 :]:
            d.node_idx += 1

        # Retire les délimiteurs entre opener et closer.
        _remove_delims(delims, openers_bottom, opener_i + 1, closer_i)
        closer_i = opener_i + 1

        if opener.count == 0:
            nodes[opener.node_idx] = None
            _remove_delims(delims, openers_bottom, opener_i, opener_i + 1)
            closer_i -= 1
        if closer.count == 0:
            nodes[closer.node_idx] = None
            _remove_delims(delims, openers_bottom, closer_i, closer_i + 1)


def _flatten_plain(nodes: list[_Node]) -> str:
    parts = []
    for nd in nodes:
        if nd.kind in ("text", "code", "raw_delim", "open_bracket", "html"):
            parts.append(nd.text)
        elif nd.kind == "image":
            parts.append(nd.text)
        else:
            parts.append(_flatten_plain(nd.children))
    return "".join(parts)


def _emit_inlines(
    nodes: list[_Node],
    out: list[dict],
    bold: bool = False,
    italic: bool = False,
    strike: bool = False,
    link: str | None = None,
) -> None:
    def append_one(text: str, *, b: bool, it: bool, st: bool, co: bool, lnk: str | None, img: str | None) -> None:
        if img is None and not text:
            return
        entry: dict = {"text": text}
        if b:
            entry["bold"] = True
        if it:
            entry["italic"] = True
        if st:
            entry["strike"] = True
        if co:
            entry["code"] = True
        if lnk is not None:
            entry["link"] = lnk
        if img is not None:
            entry["image"] = img
        if img is None and out and "image" not in out[-1]:
            prev = out[-1]
            if (
                prev.get("bold", False) == b
                and prev.get("italic", False) == it
                and prev.get("strike", False) == st
                and prev.get("code", False) == co
                and prev.get("link") == lnk
            ):
                prev["text"] += text
                return
        out.append(entry)

    for nd in nodes:
        if nd.kind in ("text", "raw_delim", "open_bracket"):
            append_one(nd.text, b=bold, it=italic, st=strike, co=False, lnk=link, img=None)
        elif nd.kind == "code":
            append_one(nd.text, b=bold, it=italic, st=strike, co=True, lnk=link, img=None)
        elif nd.kind == "html":
            append_one(nd.text, b=False, it=False, st=False, co=False, lnk=None, img=None)
        elif nd.kind == "image":
            append_one(nd.text, b=False, it=False, st=False, co=False, lnk=link, img=nd.url)
        elif nd.kind == "emph":
            _emit_inlines(nd.children, out, bold=bold, italic=True, strike=strike, link=link)
        elif nd.kind == "strong":
            _emit_inlines(nd.children, out, bold=True, italic=italic, strike=strike, link=link)
        elif nd.kind == "strike":
            _emit_inlines(nd.children, out, bold=bold, italic=italic, strike=True, link=link)
        elif nd.kind == "link":
            _emit_inlines(nd.children, out, bold=bold, italic=italic, strike=strike, link=nd.url)


def _parse_inlines(text: str, refs: dict[str, str]) -> list[dict]:
    nodes: list[_Node | None] = []
    delims: list[_Delim] = []
    brackets: list[_Bracket] = []
    i = 0
    n = len(text)

    while i < n:
        ch = text[i]

        # 1. Échappement et saut de ligne forcé par `\`.
        if ch == "\\":
            if i + 1 < n and text[i + 1] == "\n":
                nodes.append(_Node("text", "\n"))
                i += 2
                while i < n and text[i] in " \t":
                    i += 1
                continue
            if i + 1 < n and text[i + 1] in ASCII_PUNCT:
                nodes.append(_Node("text", text[i + 1]))
                i += 2
                continue
            nodes.append(_Node("text", "\\"))
            i += 1
            continue

        # 2. Saut de ligne (forcé par 2+ espaces, sinon simple → espace).
        if ch == "\n":
            hard = False
            if nodes and nodes[-1] is not None and nodes[-1].kind == "text":
                prev = nodes[-1].text
                stripped = prev.rstrip(" ")
                trailing = len(prev) - len(stripped)
                if trailing >= 2:
                    hard = True
                nodes[-1].text = stripped
            nodes.append(_Node("text", "\n" if hard else " "))
            i += 1
            while i < n and text[i] in " \t":
                i += 1
            continue

        # 3. Code en ligne (backticks de même longueur).
        if ch == "`":
            j = i
            while j < n and text[j] == "`":
                j += 1
            ticks = j - i
            # Cherche une suite fermante de longueur exactement `ticks`.
            k = j
            close_pos = None
            while k < n:
                if text[k] == "`":
                    m = k
                    while m < n and text[m] == "`":
                        m += 1
                    if m - k == ticks:
                        close_pos = (k, m)
                        break
                    k = m
                else:
                    k += 1
            if close_pos is not None:
                raw_code = text[j : close_pos[0]].replace("\n", " ")
                if len(raw_code) >= 2 and raw_code[0] == " " and raw_code[-1] == " " and raw_code.strip(" "):
                    raw_code = raw_code[1:-1]
                nodes.append(_Node("code", raw_code))
                i = close_pos[1]
            else:
                nodes.append(_Node("text", text[i:j]))
                i = j
            continue

        # 4. Liens automatiques et HTML en ligne.
        if ch == "<":
            m_uri = _AUTOLINK_URI_RE.match(text[i:])
            if m_uri:
                url = m_uri.group(1)
                nodes.append(_Node("link", url=url, children=[_Node("text", url)]))
                i += m_uri.end()
                continue
            m_mail = _AUTOLINK_EMAIL_RE.match(text[i:])
            if m_mail:
                mail = m_mail.group(1)
                nodes.append(_Node("link", url="mailto:" + mail, children=[_Node("text", mail)]))
                i += m_mail.end()
                continue
            m_html = _INLINE_HTML_RE.match(text[i:])
            if m_html:
                nodes.append(_Node("html", m_html.group(0)))
                i += m_html.end()
                continue
            nodes.append(_Node("text", "<"))
            i += 1
            continue

        # 5. Entités HTML (avec point-virgule obligatoire).
        if ch == "&":
            m_ent = _ENTITY_RE.match(text, i)
            if m_ent:
                nodes.append(_Node("text", _decode_entity(m_ent)))
                i = m_ent.end()
                continue
            nodes.append(_Node("text", "&"))
            i += 1
            continue

        # 6. Délimiteurs d'emphase et barré (*, _, ~).
        if ch in "*_~":
            j = i
            while j < n and text[j] == ch:
                j += 1
            count = j - i
            before = text[i - 1] if i > 0 else ""
            after = text[j] if j < n else ""
            before_ws = _is_ws(before)
            after_ws = _is_ws(after)
            before_p = _is_punct(before)
            after_p = _is_punct(after)
            left_flanking = (not after_ws) and ((not after_p) or before_ws or before_p)
            right_flanking = (not before_ws) and ((not before_p) or after_ws or after_p)
            if ch == "_":
                can_open = left_flanking and ((not right_flanking) or before_p)
                can_close = right_flanking and ((not left_flanking) or after_p)
            elif ch == "~":
                can_open = left_flanking and count <= 2
                can_close = right_flanking and count <= 2
            else:
                can_open = left_flanking
                can_close = right_flanking
            node_idx = len(nodes)
            nodes.append(_Node("raw_delim", text[i:j]))
            if can_open or can_close:
                delims.append(_Delim(ch, count, count, can_open, can_close, node_idx))
            i = j
            continue

        # 7. Ouverture d'image `![` ou de lien `[`.
        if ch == "!" and i + 1 < n and text[i + 1] == "[":
            node_idx = len(nodes)
            nodes.append(_Node("open_bracket", "!["))
            brackets.append(_Bracket(is_image=True, node_idx=node_idx, delim_idx=len(delims), start=i + 2))
            i += 2
            continue
        if ch == "[":
            node_idx = len(nodes)
            nodes.append(_Node("open_bracket", "["))
            brackets.append(_Bracket(is_image=False, node_idx=node_idx, delim_idx=len(delims), start=i + 1))
            i += 1
            continue

        # 8. Fermeture `]` : résolution de lien ou d'image (en ligne ou de référence).
        if ch == "]":
            if not brackets:
                nodes.append(_Node("text", "]"))
                i += 1
                continue
            opener = brackets.pop()
            if not opener.active:
                nodes.append(_Node("text", "]"))
                i += 1
                continue
            matched_url: str | None = None
            next_i = i + 1
            # Forme en ligne : `[text](url)`
            if next_i < n and text[next_i] == "(":
                res = _parse_inline_dest_and_title(text, next_i)
                if res is not None:
                    matched_url, next_i = res
            # Forme de référence complète `[text][ref]` ou réduite `[text][]`
            if matched_url is None and next_i < n and text[next_i] == "[":
                ref_res = _parse_ref_bracket(text, next_i)
                if ref_res is not None:
                    ref_label, after_ref = ref_res
                    key = _norm_label(ref_label) if ref_label else _norm_label(text[opener.start : i])
                    if key in refs:
                        matched_url = refs[key]
                        next_i = after_ref
            # Forme raccourcie `[ref]` (seulement si non suivie de `[` ouvrant une autre réf)
            if matched_url is None:
                key = _norm_label(text[opener.start : i])
                if key in refs:
                    matched_url = refs[key]

            if matched_url is None:
                nodes.append(_Node("text", "]"))
                i += 1
                continue

            # Applique l'emphase à l'intérieur du lien/image, puis enveloppe.
            _process_emphasis(nodes, delims, opener.delim_idx)
            inner_nodes: list[_Node] = []
            for k in range(opener.node_idx + 1, len(nodes)):
                nd = nodes[k]
                if nd is not None:
                    inner_nodes.append(nd)
                    nodes[k] = None
            if opener.is_image:
                alt = _flatten_plain(inner_nodes)
                nodes[opener.node_idx] = _Node("image", text=alt, url=matched_url)
            else:
                nodes[opener.node_idx] = _Node("link", url=matched_url, children=inner_nodes)
                # Interdit les liens imbriqués (CommonMark).
                for b in brackets:
                    if not b.is_image:
                        b.active = False
            del nodes[opener.node_idx + 1 :]
            del delims[opener.delim_idx :]
            i = next_i
            continue

        # 9. Texte ordinaire jusqu'au prochain caractère spécial.
        j = i + 1
        while j < n and text[j] not in "\\\n`<&*_~![ ]":
            j += 1
        # Avance aussi sur les espaces ordinaires qui ne précèdent pas `\n`.
        while j < n and text[j] == " ":
            j += 1
        nodes.append(_Node("text", text[i:j]))
        i = j

    _process_emphasis(nodes, delims, 0)
    final_nodes = [nd for nd in nodes if nd is not None]
    out: list[dict] = []
    _emit_inlines(final_nodes, out)
    return out


def _resolve_inlines(blocks: list[dict], refs: dict[str, str]) -> list[dict]:
    out = []
    for block in blocks:
        kind = block["type"]
        if kind == "heading":
            out.append({"type": "heading", "level": block["level"], "inlines": _parse_inlines(block["_raw"], refs)})
        elif kind == "paragraph":
            out.append({"type": "paragraph", "inlines": _parse_inlines(block["_raw"], refs)})
        elif kind == "quote":
            out.append({"type": "quote", "blocks": _resolve_inlines(block["blocks"], refs)})
        elif kind == "list":
            new_items = []
            for item in block["items"]:
                entry: dict = {}
                if "checked" in item:
                    entry["checked"] = item["checked"]
                entry["blocks"] = _resolve_inlines(item["blocks"], refs)
                new_items.append(entry)
            node: dict = {"type": "list", "ordered": block["ordered"], "tight": block["tight"], "items": new_items}
            if block["ordered"]:
                node["start"] = block["start"]
            out.append(node)
        elif kind == "table":
            head = [_parse_inlines(cell, refs) for cell in block["_head"]]
            rows = [[_parse_inlines(cell, refs) for cell in row] for row in block["_rows"]]
            out.append({"type": "table", "align": block["align"], "head": head, "rows": rows})
        else:
            out.append(block)
    return out


def parse(src: str) -> list[dict]:
    """Analyse un texte Markdown et renvoie la liste de blocs du modèle commun."""
    normalized = src.replace("\r\n", "\n").replace("\r", "\n")
    lines = normalized.split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    refs: dict[str, str] = {}
    raw_blocks = _parse_blocks(lines, refs, allow_frontmatter=True)
    return _resolve_inlines(raw_blocks, refs)


# --------------------------------------------------------------------------- #
# Tableaux : largeur des colonnes et retour à la ligne dans les cellules
# --------------------------------------------------------------------------- #


def display_width(text: str) -> int:
    """Largeur approximative en colonnes (caractères larges CJK/emojis = 2) pour aligner les tableaux."""
    w = 0
    for ch in text:
        if unicodedata.combining(ch):
            continue
        ea = unicodedata.east_asian_width(ch)
        w += 2 if ea in ("W", "F") else 1
    return w


def table_column_widths(natural: list[int], width: int | None) -> list[int]:
    """Largeur de chaque colonne d'un tableau : la largeur naturelle, puis on réduit la plus large
    tant que le tableau dépasse `width` colonnes (même règle que la version terminal)."""
    col_w = [max(1, w) for w in natural]
    if not width:
        return col_w

    def total() -> int:
        return sum(col_w) + 3 * max(0, len(col_w) - 1)

    while col_w and total() > width:
        idx = max(range(len(col_w)), key=lambda i: col_w[i])
        if col_w[idx] <= 3:
            break
        col_w[idx] -= 1
    return col_w


def wrap_segments(segs: list[tuple[str, list[str]]], width: int) -> list[list[tuple[str, list[str]]]]:
    """Coupe les segments `(texte, [tags])` d'une cellule en lignes de `width` colonnes au plus :
    retour à la ligne entre les mots, comme un paragraphe, et coupure d'un mot trop long."""
    width = max(1, width)
    words: list[list[tuple[str, list[str]]]] = []
    word: list[tuple[str, list[str]]] = []
    for text, tags in segs:
        for ch in text:
            if ch == " ":
                if word:
                    words.append(word)
                    word = []
            else:
                word.append((ch, tags))
    if word:
        words.append(word)

    lines: list[list[tuple[str, list[str]]]] = [[]]
    line_w = 0
    for word in words:
        word_w = sum(display_width(ch) for ch, _ in word)
        line = lines[-1]
        if line and line_w + 1 + word_w <= width:
            # L'espace garde le style des mots qu'il sépare s'ils ont le même (lien, code…).
            space_tags = word[0][1] if line[-1][1] == word[0][1] else []
            line.append((" ", space_tags))
            line.extend(word)
            line_w += 1 + word_w
            continue
        if line:
            lines.append([])
            line_w = 0
        for ch, tags in word:
            cw = display_width(ch)
            if line_w and line_w + cw > width:
                lines.append([])
                line_w = 0
            lines[-1].append((ch, tags))
            line_w += cw

    result = []
    for chars in lines:
        merged: list[tuple[str, list[str]]] = []
        for ch, tags in chars:
            if merged and merged[-1][1] == tags:
                merged[-1] = (merged[-1][0] + ch, tags)
            else:
                merged.append((ch, tags))
        result.append(merged)
    return result
