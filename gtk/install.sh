#!/bin/sh
# Installe Sidetty pour l'utilisateur courant : commande `sidetty`, entrée dans
# le menu des applications et icône. Aucun droit root requis (sauf pour apt).
#   ./install.sh              installer ou mettre à jour
#   ./install.sh --uninstall  désinstaller
# Lancé depuis un clone (la commande pointe vers les sources : `git pull` met à jour), ou par
# install-gtk.sh depuis l'archive d'une release, dont il fait partie.
set -e

HERE="$(cd "$(dirname "$0")" && pwd)"
APP_ID="io.github.LambertMondo.Sidetty"
case "${XDG_DATA_HOME:-}" in
    /*) DATA_HOME="$XDG_DATA_HOME" ;;
    *) DATA_HOME="$HOME/.local/share" ;;
esac
BIN_DIR="$HOME/.local/bin"
APPS_DIR="$DATA_HOME/applications"
ICON_DIR="$DATA_HOME/icons/hicolor/scalable/apps"

LOCALE="${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}"
IS_FR=0
case "$LOCALE" in
    fr|fr_*|fr-*|fr.*|fr@*) IS_FR=1 ;;
esac

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$BIN_DIR/sidetty" "$APPS_DIR/$APP_ID.desktop" "$ICON_DIR/$APP_ID.svg"
    update-desktop-database "$APPS_DIR" >/dev/null 2>&1 || true
    gtk-update-icon-cache -f -t "$DATA_HOME/icons/hicolor" >/dev/null 2>&1 || true
    if [ "$IS_FR" = 1 ]; then
        echo "Sidetty désinstallé (tes réglages restent dans ~/.config/sidetty)."
    else
        echo "Sidetty uninstalled (your settings remain in ~/.config/sidetty)."
    fi
    exit 0
fi

if ! /usr/bin/python3 -c 'import gi, cairo; gi.require_version("Gtk", "4.0"); gi.require_version("Adw", "1"); gi.require_version("Vte", "3.91"); from gi.repository import Gtk, Adw, Vte' 2>/dev/null; then
    if [ "$IS_FR" = 1 ]; then
        echo "Dépendances manquantes. Sur Ubuntu/Debian :"
    else
        echo "Missing dependencies. On Ubuntu/Debian:"
    fi
    echo "  sudo apt install python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91"
    exit 1
fi

mkdir -p "$BIN_DIR" "$APPS_DIR" "$ICON_DIR"
chmod +x "$HERE/bin/sidetty"
cp "$HERE/sidetty/data/icons/hicolor/scalable/apps/$APP_ID.svg" "$ICON_DIR/$APP_ID.svg"
/usr/bin/python3 -c '
import sys
src, dst, bin_path = sys.argv[1], sys.argv[2], sys.argv[3]
val = bin_path.replace("%", "%%")
reserved = " \t\n\"'\''\\><~|&;$*?#()`="
if any(c in val for c in reserved):
    # 1) Quoting d'\''argument Exec="..." (Desktop Entry Spec), 2) échappement de chaîne .desktop (\ -> \\).
    val = val.replace("\\", "\\\\").replace("\"", "\\\"").replace("$", "\\$").replace("`", "\\`")
    val = "\"" + val + "\""
    val = val.replace("\\", "\\\\")
with open(src, encoding="utf-8") as f:
    text = f.read().replace("@BIN@", val)
with open(dst, "w", encoding="utf-8") as f:
    f.write(text)
' "$HERE/data/$APP_ID.desktop.in" "$APPS_DIR/$APP_ID.desktop" "$BIN_DIR/sidetty"
# Le lien en dernier : si une étape échoue avant, `sidetty` lance toujours la version d'avant.
ln -sf "$HERE/bin/sidetty" "$BIN_DIR/sidetty"
update-desktop-database "$APPS_DIR" >/dev/null 2>&1 || true
gtk-update-icon-cache -f -t "$DATA_HOME/icons/hicolor" >/dev/null 2>&1 || true

if [ "$IS_FR" = 1 ]; then
    echo "Sidetty est installé."
    echo "  - depuis le menu des applications : « Sidetty »"
    echo "  - depuis un terminal : sidetty [dossier…]"
else
    echo "Sidetty is installed."
    echo "  - from the applications menu: \"Sidetty\""
    echo "  - from a terminal: sidetty [folder…]"
fi
