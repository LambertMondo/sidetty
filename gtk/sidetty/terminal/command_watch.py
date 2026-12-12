"""Suivi de la fin des commandes longues dans un terminal (sans dépendance à gi)."""

from ..i18n import tr

LONG_COMMAND_SECS = 10
# Silence après lequel un terminal qui écrivait est considéré au repos (pastille verte).
ACTIVITY_QUIET_SECONDS = 4


def busy_burst_ended(busy_since, last_output, now, quiet=ACTIVITY_QUIET_SECONDS):
    """Fin d'une série de sorties : les terminaux se sont tus depuis `quiet` secondes. Renvoie la
    durée de la série (du premier au dernier octet écrit), ou `None` si elle continue."""
    if busy_since is None or now - last_output <= quiet:
        return None
    return max(0.0, last_output - busy_since)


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
