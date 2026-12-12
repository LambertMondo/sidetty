"""Téléchargement de Helix par sidetty, avec sa fenêtre de progression.

Même comportement que la fenêtre de la version terminal (`render_helix_download` dans
`tui/src/ui/mod.rs`) : barre de progression et étape, « Masquer » (le téléchargement continue),
« Annuler » ; après une erreur, « Réessayer » ou « Fermer ».
"""

from __future__ import annotations

import platform
import threading

import gi

gi.require_version("Adw", "1")
gi.require_version("Gtk", "4.0")
from gi.repository import Adw, GLib, Gtk  # noqa: E402

from ...files import editor as editor_mod  # noqa: E402
from ...i18n import tr  # noqa: E402


def _megabytes(count: int) -> str:
    return str((count + 500_000) // 1_000_000)


class HelixDownload:
    """Un téléchargement de Helix. `on_done(ok)` est appelé une fois, à la fin : réussite, ou
    échec abandonné (annulé, fenêtre d'erreur fermée, erreur pendant que la fenêtre était masquée)."""

    def __init__(self, window, missing: bool, opens_file: bool, on_done):
        self.window = window
        self.missing = missing
        self.opens_file = opens_file
        self.on_done = on_done
        self.error: str | None = None
        self.dialog: Adw.AlertDialog | None = None
        self.bar: Gtk.ProgressBar | None = None
        self.step: Gtk.Label | None = None
        self._done = False
        self.cancel = threading.Event()
        found = editor_mod.helix_asset(platform.machine())
        self.total = found[2] if found else 0
        self.progress: tuple = ("download", 0, self.total)
        self._start()

    # -- téléchargement ----------------------------------------------------- #

    def _start(self) -> None:
        self.error = None
        self.cancel = threading.Event()
        cancel = self.cancel

        def report(*step):
            GLib.idle_add(self._on_progress, cancel, step)

        def work():
            try:
                editor_mod.download_helix(platform.machine(), progress=report, cancel=cancel)
            except OSError as exc:
                GLib.idle_add(self._on_finished, cancel, str(exc))
                return
            GLib.idle_add(self._on_finished, cancel, None)

        threading.Thread(target=work, daemon=True).start()

    def _on_progress(self, cancel: threading.Event, step) -> bool:
        if self._done or cancel is not self.cancel:
            return False
        self.progress = step
        self._refresh()
        return False

    def _on_finished(self, cancel: threading.Event, error: str | None) -> bool:
        if self._done or cancel is not self.cancel:
            return False  # fin d'un essai déjà remplacé ou annulé
        if error is None:
            self._done = True
            self._close_dialog()
            self.on_done(True)
        elif cancel.is_set():
            self._done = True
            self.window.toast(tr("Téléchargement de Helix annulé."))
            self.on_done(False)
        elif self.dialog is not None:
            # La fenêtre est ouverte : l'erreur s'y affiche, avec « Réessayer ».
            self.error = error
            self._show_error()
        else:
            self._done = True
            self.window.toast(error)
            self.on_done(False)
        return False

    # -- fenêtre ------------------------------------------------------------ #

    def present(self) -> None:
        """Montre la fenêtre de progression (de nouveau, si elle a été masquée)."""
        if self._done or self.dialog is not None:
            return
        size = str(editor_mod.HELIX_DOWNLOAD_MB)
        if self.missing:
            body = tr("Aucun éditeur trouvé : sidetty télécharge Helix ({size} Mo)…", size=size)
        else:
            body = tr("sidetty télécharge Helix ({size} Mo)…", size=size)
        if self.opens_file:
            body += "\n" + tr("Le fichier s'ouvrira dans Helix dès qu'il sera prêt.")
        else:
            body += "\n" + tr("Ensuite, les fichiers s'ouvriront dans Helix.")
        dialog = Adw.AlertDialog(heading=tr("Installation de Helix"), body=body)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        self.bar = Gtk.ProgressBar(show_text=True)
        self.step = Gtk.Label(xalign=0, wrap=True)
        self.step.add_css_class("dim-label")
        box.append(self.bar)
        box.append(self.step)
        dialog.set_extra_child(box)
        dialog.add_response("hide", tr("Masquer"))
        dialog.add_response("cancel", tr("Annuler"))
        dialog.set_response_appearance("cancel", Adw.ResponseAppearance.DESTRUCTIVE)
        dialog.set_default_response("hide")
        dialog.set_close_response("hide")
        dialog.connect("response", self._on_response)
        self.dialog = dialog
        self._refresh()
        dialog.present(self.window)

    def _refresh(self) -> None:
        if self.bar is None or self.step is None:
            return
        kind = self.progress[0]
        if kind == "download":
            done, total = self.progress[1], self.progress[2]
            self.bar.set_fraction(min(1.0, done / total) if total else 0.0)
            self.bar.set_text(tr("{done} / {total} Mo", done=_megabytes(done), total=_megabytes(total)))
            self.step.set_label(tr("Téléchargement depuis le site officiel de Helix…"))
        else:
            self.bar.set_fraction(1.0)
            self.bar.set_text("")
            self.step.set_label(tr("Vérification de l'archive…") if kind == "verify" else tr("Installation…"))

    def _show_error(self) -> None:
        dialog = self.dialog
        if dialog is None:
            return
        dialog.set_body(self.error or "")
        dialog.get_extra_child().set_visible(False)
        for response in ("hide", "cancel"):
            dialog.remove_response(response)
        dialog.add_response("close", tr("Fermer"))
        dialog.add_response("retry", tr("Réessayer"))
        dialog.set_response_appearance("retry", Adw.ResponseAppearance.SUGGESTED)
        dialog.set_default_response("retry")
        dialog.set_close_response("close")

    def _close_dialog(self) -> None:
        dialog, self.dialog = self.dialog, None
        self.bar = self.step = None
        if dialog is not None:
            dialog.force_close()

    def _on_response(self, dialog, response: str) -> None:
        if dialog is not self.dialog:
            return
        self.dialog = None
        self.bar = self.step = None
        if response == "cancel":
            self.cancel.set()
            if not self._done:
                self._done = True
                self.window.toast(tr("Téléchargement de Helix annulé."))
                self.on_done(False)
        elif response == "retry":
            self.progress = ("download", 0, self.total)
            self._start()
            GLib.idle_add(lambda: (self.present(), False)[1])
        elif response == "close":
            if not self._done:
                self._done = True
                self.on_done(False)
