"""Petits utilitaires partagés."""

import os
import threading
import time

from gi.repository import GLib, Graphene, Gtk


def run_async(func, callback=None):
    """Exécute func() dans un thread, puis callback(résultat, erreur) dans la boucle GTK."""

    def deliver(result, error):
        callback(result, error)
        return False

    def worker():
        try:
            result, error = func(), None
        except Exception as exc:  # remonté à l'interface, jamais avalé
            result, error = None, exc
        if callback is not None:
            GLib.idle_add(deliver, result, error)

    threading.Thread(target=worker, daemon=True).start()


def safe_text(text):
    """Texte affichable même si git a renvoyé des octets non UTF-8."""
    return text.encode("utf-8", "surrogateescape").decode("utf-8", "replace")


def shorten_home(path):
    home = os.path.expanduser("~")
    if path == home:
        return "~"
    if path.startswith(home + os.sep):
        return "~" + path[len(home):]
    return path


def relative_time(ts, short=False):
    delta = max(0, time.time() - ts)
    minutes = delta / 60
    hours = minutes / 60
    days = hours / 24
    if short:
        if minutes < 1:
            return "< 1 min"
        if minutes < 60:
            return f"{int(minutes)} min"
        if hours < 24:
            return f"{int(hours)} h"
        if days < 30:
            return f"{int(days)} j"
        if days < 365:
            return f"{int(days / 30)} mois"
        return f"{int(days / 365)} an"
    if minutes < 1:
        return "à l'instant"
    if minutes < 60:
        return f"il y a {int(minutes)} min"
    if hours < 24:
        return f"il y a {int(hours)} h"
    if days < 30:
        return f"il y a {int(days)} j"
    if days < 365:
        return f"il y a {int(days / 30)} mois"
    years = int(days / 365)
    return f"il y a {years} an{'s' if years > 1 else ''}"


def format_date(ts):
    return time.strftime("%d/%m/%Y %H:%M", time.localtime(ts))


def clear_box(box):
    child = box.get_first_child()
    while child is not None:
        nxt = child.get_next_sibling()
        box.remove(child)
        child = nxt


def save_widget_png(widget, path):
    """Rend un widget (ou une fenêtre) dans un PNG : utile pour les captures de test."""
    width, height = widget.get_width(), widget.get_height()
    paintable = Gtk.WidgetPaintable.new(widget)
    snapshot = Gtk.Snapshot()
    paintable.snapshot(snapshot, width, height)
    node = snapshot.to_node()
    if node is None:
        return False
    renderer = widget.get_native().get_renderer()
    rect = Graphene.Rect().init(0, 0, width, height)
    texture = renderer.render_texture(node, rect)
    texture.save_to_png(path)
    return True
