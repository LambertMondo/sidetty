"""Logique pure du rail latéral et des cartes repliables (sans dépendance à gi)."""

import unicodedata

# --- Partie A : rail fin -------------------------------------------------- #

# Hauteur réservée au bouton déplier + séparateur + indicateurs bas (en px).
RAIL_BUTTON_HEIGHT = 36
RAIL_TOP_RESERVED = 44
RAIL_SEP_HEIGHT = 12
RAIL_AGENTS_HEIGHT = 44
RAIL_GIT_HEIGHT = 34


def project_initial(name):
    """Initiale en majuscule d'un nom de projet (largeur 1 ; repli sur « · »)."""
    text = (name or "").strip()
    if not text:
        text = name or ""
    if not text:
        return "·"
    ch = text[0].upper()
    if not ch:
        return "·"
    ch = ch[0]
    cat = unicodedata.category(ch)
    if cat.startswith(("C", "M", "Z")):
        return "·"
    if unicodedata.east_asian_width(ch) in ("W", "F"):
        return "·"
    # Émojis et symboles hors BMP (largeur 2 en terminal).
    if ord(ch) >= 0x1F000:
        return "·"
    return ch


def git_changes_badge(count):
    """Libellé compact du nombre de modifications git (3 colonnes au plus)."""
    if count <= 0:
        return "✓"
    if count <= 99:
        return f"±{count}"
    return "99+"


def agents_rail_badge(count):
    """Libellé compact du nombre d'agents dans le rail (au-delà de 9 : « ⚙+ »)."""
    if count <= 9:
        return f"⚙{count}"
    return "⚙+"


def visible_project_indices(total, active_index, max_rows):
    """Indices des projets visibles dans le rail, en gardant toujours le projet actif."""
    if total <= 0 or max_rows <= 0:
        return []
    if total <= max_rows:
        return list(range(total))
    if active_index is not None and 0 <= active_index < total and active_index >= max_rows:
        start = active_index + 1 - max_rows
        return list(range(start, active_index + 1))
    return list(range(max_rows))


def max_rail_projects(height, has_agents, has_git):
    """Nombre maximal de projets affichables dans le rail GTK pour une hauteur donnée."""
    if height <= 0:
        return None
    reserved = RAIL_TOP_RESERVED
    if has_agents or has_git:
        reserved += RAIL_SEP_HEIGHT
    if has_agents:
        reserved += RAIL_AGENTS_HEIGHT
    if has_git:
        reserved += RAIL_GIT_HEIGHT
    avail = max(0, height - reserved)
    return max(1, avail // RAIL_BUTTON_HEIGHT)


# --- Partie B : cartes repliables ----------------------------------------- #

CARD_NAMES = ("projects", "agents", "git", "graph")


def normalize_collapsed_cards(raw):
    """Filtre une liste lue depuis state.json pour ne garder que les cartes connues."""
    if not isinstance(raw, list):
        return set()
    valid = set(CARD_NAMES)
    return {item for item in raw if isinstance(item, str) and item in valid}


def serialize_collapsed_cards(cards):
    """Renvoie la liste ordonnée des noms stables de cartes repliées."""
    return [name for name in CARD_NAMES if name in cards]
