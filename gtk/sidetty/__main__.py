"""Point d'entrée : `python3 -m sidetty [DOSSIER…]`."""

import os
import sys

# Variables héritées d'une session d'outil (Claude Code, Cursor, VS Code…) qui
# perturberaient les shells ouverts dans Sidetty : par exemple `claude` refuse
# de démarrer s'il croit tourner dans une autre session Claude Code.
_SCRUB_EXACT = {
    # Socket de l'instance qui nous a lancés (sert à sidetty-tui seulement : l'application de
    # bureau ne s'ouvre que dans une fenêtre). Nos terminaux reçoivent le nôtre.
    "SIDETTY_IPC",
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "ELECTRON_RUN_AS_NODE",
}
_SCRUB_PREFIXES = ("VSCODE_", "CURSOR_")


def _scrub_environment():
    for key in list(os.environ):
        if key in _SCRUB_EXACT or key.startswith(_SCRUB_PREFIXES):
            del os.environ[key]
    askpass = os.environ.get("GIT_ASKPASS", "").lower()
    if any(word in askpass for word in ("vscode", "cursor", "code")):
        del os.environ["GIT_ASKPASS"]


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "agent":
        # Traité avant _scrub_environment() et avant tout import de gi :
        # l'environnement de la commande enveloppée reste intact et aucune dépendance GTK n'est requise.
        from .agents import cli as agent_cli
        from . import i18n

        i18n.init()
        return agent_cli.run(sys.argv[2:])

    _scrub_environment()
    from . import i18n

    i18n.init()
    try:
        import gi

        gi.require_version("Gtk", "4.0")
        gi.require_version("Gdk", "4.0")
        gi.require_version("Adw", "1")
        gi.require_version("Vte", "3.91")
        gi.require_version("Graphene", "1.0")
        gi.require_version("Pango", "1.0")
        gi.require_version("PangoCairo", "1.0")
    except (ImportError, ValueError) as exc:
        sys.stderr.write(
            i18n.tr(
                "sidetty : dépendance manquante ({err}).\n"
                "Sur Ubuntu/Debian : sudo apt install python3-gi gir1.2-gtk-4.0 "
                "gir1.2-adw-1 gir1.2-vte-3.91\n",
                err=exc,
            )
        )
        return 1

    from .app import SidettyApp

    return SidettyApp().run(sys.argv)


if __name__ == "__main__":
    sys.exit(main())
