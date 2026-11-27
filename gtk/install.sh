#!/bin/sh
# Installe Sidetty pour l'utilisateur courant : commande `sidetty`, entrée dans
# le menu des applications et icône. Aucun droit root requis (sauf pour apt).
#   ./install.sh              installer ou mettre à jour
#   ./install.sh --uninstall  désinstaller
set -e

HERE="$(cd "$(dirname "$0")" && pwd)"
APP_ID="io.github.LambertMondo.Sidetty"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
BIN_DIR="$HOME/.local/bin"
APPS_DIR="$DATA_HOME/applications"
ICON_DIR="$DATA_HOME/icons/hicolor/scalable/apps"

if [ "$1" = "--uninstall" ]; then
    rm -f "$BIN_DIR/sidetty" "$APPS_DIR/$APP_ID.desktop" "$ICON_DIR/$APP_ID.svg"
    update-desktop-database "$APPS_DIR" >/dev/null 2>&1 || true
    echo "Sidetty désinstallé (tes réglages restent dans ~/.config/sidetty)."
    exit 0
fi

if ! /usr/bin/python3 -c 'import gi, cairo; gi.require_version("Gtk", "4.0"); gi.require_version("Adw", "1"); gi.require_version("Vte", "3.91"); from gi.repository import Gtk, Adw, Vte' 2>/dev/null; then
    echo "Dépendances manquantes. Sur Ubuntu/Debian :"
    echo "  sudo apt install python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91"
    exit 1
fi

mkdir -p "$BIN_DIR" "$APPS_DIR" "$ICON_DIR"
chmod +x "$HERE/bin/sidetty"
ln -sf "$HERE/bin/sidetty" "$BIN_DIR/sidetty"
cp "$HERE/sidetty/data/icons/hicolor/scalable/apps/$APP_ID.svg" "$ICON_DIR/$APP_ID.svg"
sed "s|@BIN@|$BIN_DIR/sidetty|" "$HERE/data/$APP_ID.desktop.in" > "$APPS_DIR/$APP_ID.desktop"
update-desktop-database "$APPS_DIR" >/dev/null 2>&1 || true

echo "Sidetty est installé."
echo "  - depuis le menu des applications : « Sidetty »"
echo "  - depuis un terminal : sidetty [dossier…]"
