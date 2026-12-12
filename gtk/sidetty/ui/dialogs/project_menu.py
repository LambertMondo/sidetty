"""Menu d'un projet (clic droit sur la liste des projets, Maj+F10 ou touche Menu).

Mêmes entrées, même ordre que la version terminal (`tui/src/ui/project_menu.rs`), vérifiés sur
`tests/fixtures/project_menu/cases.toml`. Ce module n'importe jamais `gi`.
"""

from __future__ import annotations

from ...i18n import N_

SEPARATOR = "-"

# Identifiant → (libellé à traduire, action de fenêtre). Les actions qui ont un raccourci
# l'affichent d'elles-mêmes dans le menu.
ENTRIES = {
    "new-terminal": (N_("Nouveau terminal"), "win.new-tab"),
    "quick-open": (N_("Ouvrir un fichier…"), "win.quick-open"),
    "search": (N_("Rechercher dans ce projet…"), "win.search-project"),
    "editor": (N_("Ouvrir dans l'éditeur"), "win.editor-open-project"),
    "new-worktree": (N_("Nouveau worktree…"), "win.new-worktree"),
    "remove-worktree": (N_("Supprimer ce worktree…"), "win.remove-worktree"),
    "remove": (N_("Retirer de la liste"), "win.remove-project"),
}


def entry_ids(is_git: bool, linked_worktree: bool) -> list[str]:
    """Identifiants des entrées, dans l'ordre d'affichage ; `SEPARATOR` sépare deux groupes."""
    ids = ["new-terminal", "quick-open", "search", "editor", SEPARATOR]
    if is_git:
        ids.append("new-worktree")
    if linked_worktree:
        ids.append("remove-worktree")
    if is_git or linked_worktree:
        ids.append(SEPARATOR)
    ids.append("remove")
    return ids


def sections(is_git: bool, linked_worktree: bool) -> list[list[tuple[str, str]]]:
    """Entrées groupées par section : `[[(libellé à traduire, action), …], …]`."""
    groups: list[list[tuple[str, str]]] = [[]]
    for entry in entry_ids(is_git, linked_worktree):
        if entry == SEPARATOR:
            groups.append([])
        else:
            groups[-1].append(ENTRIES[entry])
    return [g for g in groups if g]
