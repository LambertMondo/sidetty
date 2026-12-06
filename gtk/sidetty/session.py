"""Logique pure de session (sérialisation, validation, restauration) et redimensionnement (sans gi)."""

import math
import os

CLAUDE_CONTINUE_CMD = "claude --continue"
MIN_RATIO = 0.05
MAX_RATIO = 0.95


def initial_command_for_program(program):
    """Commande à préremplir (sans Entrée) selon le programme au premier plan mémorisé."""
    if program == "claude":
        return CLAUDE_CONTINUE_CMD
    return None


def resolve_cwd(cwd, project_dir):
    """Conserve le dossier mémorisé s'il existe encore, sinon revient au dossier du projet."""
    if isinstance(cwd, str) and cwd and os.path.isdir(cwd):
        return cwd
    return project_dir


def normalize_node(raw):
    """Valide et normalise un nœud d'arbre de panneaux lu depuis state.json."""
    if not isinstance(raw, dict):
        return None
    kind = raw.get("kind")
    if kind == "pane":
        cwd = raw.get("cwd")
        cwd = cwd if isinstance(cwd, str) else ""
        program = raw.get("program")
        program = program if isinstance(program, str) and program else None
        return {"kind": "pane", "cwd": cwd, "program": program}
    if kind == "split":
        orientation = raw.get("orientation")
        if orientation not in ("horizontal", "vertical"):
            return None
        ratio = raw.get("ratio", 0.5)
        if isinstance(ratio, bool) or not isinstance(ratio, (int, float)):
            ratio = 0.5
        else:
            try:
                f = float(ratio)
            except OverflowError:
                f = math.nan
            ratio = max(MIN_RATIO, min(MAX_RATIO, f)) if math.isfinite(f) else 0.5
        start = normalize_node(raw.get("start"))
        end = normalize_node(raw.get("end"))
        if start is not None and end is not None:
            return {"kind": "split", "orientation": orientation, "ratio": ratio, "start": start, "end": end}
        return start or end
    return None


def normalize_tab(raw):
    """Valide et normalise un onglet terminal mémorisé."""
    if not isinstance(raw, dict):
        return None
    root = normalize_node(raw.get("root"))
    if root is None:
        return None
    raw_name = raw.get("name")
    name = raw_name.strip() if isinstance(raw_name, str) and raw_name.strip() else None
    active_pane = raw.get("active_pane", 0)
    if isinstance(active_pane, bool) or not isinstance(active_pane, int) or active_pane < 0:
        active_pane = 0
    zoomed = bool(raw.get("zoomed", False))
    return {"name": name, "root": root, "active_pane": active_pane, "zoomed": zoomed}


def normalize_session(raw):
    """Valide et normalise la session d'un projet ; renvoie None si vide ou illisible."""
    if not isinstance(raw, dict):
        return None
    raw_tabs = raw.get("tabs")
    if not isinstance(raw_tabs, list):
        return None
    tabs = [tab for item in raw_tabs if (tab := normalize_tab(item)) is not None]
    if not tabs:
        return None
    active_tab = raw.get("active_tab", 0)
    if isinstance(active_tab, bool) or not isinstance(active_tab, int):
        active_tab = 0
    active_tab = max(0, min(len(tabs) - 1, active_tab))
    return {"tabs": tabs, "active_tab": active_tab}


def rebuild_tree(node, make_leaf, make_split):
    """Reconstruit un arbre de panneaux à partir d'un nœud normalisé.

    Renvoie `(racine, feuilles)` dans l'ordre des feuilles, ou `None` si vide.
    """
    leaves = []

    def build(item):
        if not isinstance(item, dict):
            return None
        kind = item.get("kind")
        if kind == "pane":
            leaf = make_leaf(item.get("cwd", ""), item.get("program"))
            if leaf is None:
                return None
            leaves.append(leaf)
            return leaf
        if kind == "split":
            start = build(item.get("start"))
            end = build(item.get("end"))
            if start is not None and end is not None:
                return make_split(item["orientation"], float(item.get("ratio", 0.5)), start, end)
            return start or end
        return None

    root = build(node)
    if root is None or not leaves:
        return None
    return root, leaves


def compute_resize_position(pos, total, is_start, grow, min_start, min_end):
    """Calcule la nouvelle position de poignée (+/− 10 % de `total`), bornée par les minima.

    Renvoie la nouvelle position entière, ou `None` si aucun déplacement n'est possible.
    """
    if total <= min_start + min_end:
        return None
    step = max(1, round(total * 0.10))
    # Enfant de début : grandir avance la poignée ; enfant de fin : grandir la recule.
    delta = step if (grow == is_start) else -step
    new_pos = max(min_start, min(total - min_end, pos + delta))
    if new_pos == pos:
        return None
    return new_pos
