"""Suivi de la fin des commandes longues dans un terminal (sans dépendance à gi)."""

from pathlib import Path

from ..i18n import tr

LONG_COMMAND_SECS = 10
# Silence après lequel un terminal qui écrivait est considéré au repos (pastille verte).
ACTIVITY_QUIET_SECONDS = 4


def alert_allowed(mode, active, bell, last_alert, now):
    if mode != "all" and not (mode == "active" and active):
        return False
    return not bell or last_alert is None or now - last_alert >= 10


def alert_label(path, paths):
    """Le plus court suffixe qui distingue les projets de même nom."""
    target = Path(path)
    others = [Path(p).parts for p in paths if p != path]
    for parent in target.parents:
        suffix = target.relative_to(parent)
        if not any(parts[-len(suffix.parts):] == suffix.parts for parts in others):
            return str(suffix)
    return path


def format_duration(secs):
    """Formate une durée de commande (« 9 s », « 1 min 15 s », « 1 h 2 min »)."""
    s = max(0, int(secs))
    if s < 60:
        return tr("{s} s", s=s)
    if s < 3600:
        return tr("{m} min {s} s", m=s // 60, s=s % 60)
    return tr("{h} h {m} min", h=s // 3600, m=(s % 3600) // 60)


class CommandWatch:
    """Suit la durée de la commande au premier plan d'un terminal.

    Mémorise le nom et l'instant du début ; un changement de nom en cours
    de route ne réinitialise pas le compteur.
    """

    def __init__(self):
        self._running = None

    def update(self, fg, now):
        """Met à jour l'état ; renvoie (nom, secondes) à la fin d'une commande longue."""
        if fg is not None:
            if self._running is None:
                self._running = (fg, now)
            return None
        if self._running is None:
            return None
        name, started = self._running
        self._running = None
        elapsed = max(0.0, now - started)
        if elapsed >= LONG_COMMAND_SECS:
            return (name, int(elapsed))
        return None
