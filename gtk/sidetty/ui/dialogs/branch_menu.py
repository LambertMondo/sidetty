"""Menu d'une branche de la liste des projets (clic droit, Maj+F10 ou touche Menu). Sa première
entrée est aussi l'action d'un clic ou d'Entrée sur la ligne : un clic n'est jamais une bascule,
qui changerait les fichiers du dépôt sous les programmes qui y travaillent.

Mêmes entrées, même ordre que la version terminal (`tui/src/ui/branch_menu.rs`), vérifiés sur
`tests/fixtures/branches/cases.toml`. Ce module n'importe jamais `gi`.
"""

from __future__ import annotations

from ...i18n import N_

LABELS = {
    "open-project": N_("Ouvrir le dossier du dépôt"),
    "open-worktree": N_("Ouvrir son worktree"),
    "new-worktree": N_("Ouvrir dans un nouveau worktree…"),
    "switch": N_("Basculer le dépôt sur cette branche"),
}


def entry_ids(current: bool, has_worktree: bool) -> list[str]:
    """Entrées pour une branche : celle du dossier du dépôt (`current`), une branche déjà ouverte
    dans un worktree, ou une branche ouverte nulle part."""
    if current:
        return ["open-project"]
    if has_worktree:
        return ["open-worktree"]
    return ["new-worktree", "switch"]
