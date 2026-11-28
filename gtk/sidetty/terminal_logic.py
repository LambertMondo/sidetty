"""Logique pure pour l'historique des terminaux : repère de défilement et recherche (sans gi)."""

PCRE2_UTF = 0x00080000
PCRE2_UCP = 0x00020000
PCRE2_MULTILINE = 0x00000400
PCRE2_CASELESS = 0x00000008


def scroll_offset_lines(upper: float, page_size: float, value: float) -> int:
    """Nombre de lignes au-dessus du bas de l'historique (0 en bas)."""
    return max(0, round(upper - page_size - value))


def is_case_sensitive(query: str) -> bool:
    """Casse intelligente : sensible à la casse dès qu'une majuscule est présente."""
    return any(ch.isupper() for ch in query)


def search_flags(query: str) -> int:
    """Drapeaux PCRE2 pour Vte.Regex.new_for_search selon la casse intelligente."""
    flags = PCRE2_UTF | PCRE2_UCP | PCRE2_MULTILINE
    if not is_case_sensitive(query):
        flags |= PCRE2_CASELESS
    return flags


def page_scroll_target(lower: float, upper: float, page_size: float, value: float, direction: int) -> float:
    """Position cible de l'ajustement vertical après PgUp (-1) ou PgDn (+1)."""
    max_value = max(lower, upper - page_size)
    step = max(1.0, page_size)
    return max(lower, min(max_value, value + direction * step))
