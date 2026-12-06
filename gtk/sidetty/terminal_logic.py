"""Logique pure pour l'historique des terminaux : repère de défilement et recherche (sans gi)."""

import os

PCRE2_UTF = 0x00080000
PCRE2_UCP = 0x00020000
PCRE2_MULTILINE = 0x00000400
PCRE2_CASELESS = 0x00000008

# Noms de shells courants (tronqués à 15 caractères comme `/proc/<pid>/comm`).
_KNOWN_SHELLS = frozenset((
    "sh", "bash", "zsh", "fish", "dash", "ash", "ksh", "tcsh", "csh",
    "nu", "elvish", "xonsh", "pwsh", "mksh", "oksh",
))


def shell_comm_names(shell: str | None) -> frozenset[str]:
    """Noms `/proc/<pid>/comm` qui correspondent au shell lancé (ou au processus parent
    juste avant `execve`), pour distinguer le shell au repos d'un programme lancé par `exec`."""
    names = set(_KNOWN_SHELLS)
    if shell:
        base = os.path.basename(shell)
        if base:
            names.add(base[:15])
        try:
            real_base = os.path.basename(os.path.realpath(shell))
            if real_base:
                names.add(real_base[:15])
        except OSError:
            pass
    try:
        with open("/proc/self/comm", encoding="utf-8") as handle:
            own = handle.read().strip()
            if own:
                names.add(own)
    except OSError:
        pass
    return frozenset(names)


def resolve_foreground_process(
    pgrp: int, child_pid: int, comm: str | None, shell_comms: frozenset[str]
) -> str | None:
    """Déduit le nom du programme au premier plan depuis `tcgetpgrp` et `/proc/<pgrp>/comm`.
    Quand `exec` remplace le shell (ex. `exec hx`), `pgrp == child_pid` mais `comm` n'est plus
    le shell : on renvoie alors le nom du programme au lieu de `None`."""
    if pgrp <= 0:
        return None
    cleaned = comm.strip() if comm else ""
    if pgrp == child_pid:
        if not cleaned or cleaned in shell_comms:
            return None
        return cleaned
    return cleaned or "?"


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
