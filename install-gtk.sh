#!/bin/sh
# Install or update the sidetty desktop app (GTK) on Linux from GitHub Releases.
# Only the desktop app's archive is downloaded (sidetty-gtk-vX.Y.Z.tar.gz, about 220 KB, SHA-256
# verified). It is kept in ~/.local/share/sidetty/desktop/vX.Y.Z, and its install.sh adds the
# `sidetty` command to ~/.local/bin, the applications menu entry and the icon. No root rights
# needed; the system packages (GTK 4, libadwaita, VTE, PyGObject) must already be installed.
# The terminal flavour (sidetty-tui) has its own installer: install.sh.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh
#
# Options:
#   --archive FILE  Install a downloaded sidetty-gtk-vX.Y.Z.tar.gz (checked against FILE.sha256
#                   when it sits next to it, and against SIDETTY_VERSION when set)
#   --uninstall     Remove the desktop app (your settings remain in ~/.config/sidetty)
#
# Optional environment variable:
#   SIDETTY_VERSION  Release tag to install (e.g. v0.6.0). Defaults to latest.
# Set by the desktop app's update command (not meant to be set by hand):
#   SIDETTY_RUNNING_VERSION  Version the open app runs from, kept by the cleanup below.
#
# Uninstall:
#   curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh -s -- --uninstall

set -eu

REPO="LambertMondo/sidetty"
APP_ID="io.github.LambertMondo.Sidetty"

LOCALE="${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}"
IS_FR=0
case "$LOCALE" in
    fr|fr_*|fr-*|fr.*|fr@*) IS_FR=1 ;;
esac

# say "English" "Français"
say() {
    if [ "$IS_FR" = 1 ]; then printf '%s\n' "$2"; else printf '%s\n' "$1"; fi
}

err() {
    if [ "$IS_FR" = 1 ]; then printf 'erreur : %s\n' "$2" >&2; else printf 'error: %s\n' "$1" >&2; fi
    exit 1
}

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || err "required command not found: $1" "commande introuvable : $1"
}

MODE=install
ARCHIVE_FILE=
while [ $# -gt 0 ]; do
    case "$1" in
        --uninstall) MODE=uninstall ;;
        --archive)
            [ $# -ge 2 ] || err "--archive needs a file" "--archive attend un fichier"
            ARCHIVE_FILE="$2"
            shift
            ;;
        -h|--help) MODE=help ;;
        *) err "unknown option: $1 (see --help)" "option inconnue : $1 (voir --help)" ;;
    esac
    shift
done

if [ "$MODE" = help ]; then
    say "Install or update the sidetty desktop app (GTK) for the current user." \
        "Installe ou met à jour l'application de bureau sidetty (GTK) pour l'utilisateur courant."
    say "Options:" "Options :"
    say "  --archive FILE  Install a downloaded sidetty-gtk-vX.Y.Z.tar.gz" \
        "  --archive FICHIER  Installer une archive sidetty-gtk-vX.Y.Z.tar.gz déjà téléchargée"
    say "  --uninstall     Remove the desktop app" \
        "  --uninstall        Désinstaller l'application de bureau"
    say "Environment:" "Environnement :"
    say "  SIDETTY_VERSION  Tag to install (default: latest release)" \
        "  SIDETTY_VERSION  Tag à installer (par défaut : la dernière release)"
    exit 0
fi

[ -n "${HOME:-}" ] || err "HOME is not set" "HOME n'est pas défini"
case "${XDG_DATA_HOME:-}" in
    /*) DATA_HOME="$XDG_DATA_HOME" ;;
    *) DATA_HOME="$HOME/.local/share" ;;
esac
# Same paths as gtk/install.sh, which the archive carries and this script runs.
APP_DIR="$DATA_HOME/sidetty/desktop"
BIN_DIR="$HOME/.local/bin"
BIN_LINK="$BIN_DIR/sidetty"

# Version (vX.Y.Z) that the `sidetty` command runs, when it is one installed by this script.
linked_version() {
    [ -d "$APP_DIR" ] || return 1
    target="$(readlink -f "$BIN_LINK" 2>/dev/null)" || return 1
    real_app_dir="$(cd "$APP_DIR" && pwd -P)" || return 1
    case "$target" in
        "$real_app_dir"/v*/bin/sidetty)
            version="${target#"$real_app_dir"/}"
            printf '%s\n' "${version%/bin/sidetty}"
            ;;
        *) return 1 ;;
    esac
}

if [ "$MODE" = uninstall ]; then
    if linked_version >/dev/null; then
        rm -f "$BIN_LINK" "$DATA_HOME/applications/$APP_ID.desktop" \
            "$DATA_HOME/icons/hicolor/scalable/apps/$APP_ID.svg"
        update-desktop-database "$DATA_HOME/applications" >/dev/null 2>&1 || true
        gtk-update-icon-cache -f -t "$DATA_HOME/icons/hicolor" >/dev/null 2>&1 || true
        removed=1
    else
        removed=0
        if [ -e "$BIN_LINK" ] || [ -L "$BIN_LINK" ]; then
            say "$BIN_LINK does not come from this installer (a clone installed with gtk/install.sh?): left in place." \
                "$BIN_LINK ne vient pas de cet installeur (un clone installé avec gtk/install.sh ?) : laissé en place."
        fi
    fi
    if [ -d "$APP_DIR" ]; then
        rm -rf "$APP_DIR"
        rmdir "$DATA_HOME/sidetty" 2>/dev/null || true
        removed=1
    fi
    if [ "$removed" = 1 ]; then
        say "sidetty desktop app uninstalled (your settings remain in ~/.config/sidetty)." \
            "Application de bureau sidetty désinstallée (tes réglages restent dans ~/.config/sidetty)."
    else
        say "The sidetty desktop app is not installed by this installer." \
            "L'application de bureau sidetty n'est pas installée par cet installeur."
    fi
    exit 0
fi

OS="$(uname -s)"
[ "$OS" = Linux ] || err "the sidetty desktop app runs on Linux only (detected: $OS)" \
    "l'application de bureau sidetty ne tourne que sous Linux (système détecté : $OS)"

# The app runs with the system Python, where PyGObject is installed (see gtk/bin/sidetty).
if ! /usr/bin/python3 -c 'import sys; sys.exit(sys.version_info < (3, 11))' 2>/dev/null; then
    err "the desktop app needs Python 3.11 or newer as /usr/bin/python3" \
        "l'application de bureau demande Python 3.11 ou plus récent dans /usr/bin/python3"
fi
if ! /usr/bin/python3 -c 'import gi, cairo; gi.require_version("Gtk", "4.0"); gi.require_version("Adw", "1"); gi.require_version("Vte", "3.91"); from gi.repository import Gtk, Adw, Vte' >/dev/null 2>&1; then
    say "Missing dependencies: GTK 4, libadwaita, VTE and their Python bindings. Install them, then run this installer again:" \
        "Dépendances manquantes : GTK 4, libadwaita, VTE et leurs liaisons Python. Installe-les, puis relance cet installeur :"
    apt_line="sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91 python3-pygments"
    dnf_line="sudo dnf install git python3-gobject python3-cairo gtk4 libadwaita vte291-gtk4 python3-pygments"
    pacman_line="sudo pacman -S git python-gobject python-cairo gtk4 libadwaita vte4 python-pygments"
    if command -v apt-get >/dev/null 2>&1; then
        printf '  %s\n' "$apt_line"
    elif command -v dnf >/dev/null 2>&1; then
        printf '  %s\n' "$dnf_line"
    elif command -v pacman >/dev/null 2>&1; then
        printf '  %s\n' "$pacman_line"
    else
        printf '  %s\n' "Ubuntu/Debian: $apt_line" "Fedora: $dnf_line" "Arch: $pacman_line"
    fi
    exit 1
fi
if ! command -v git >/dev/null 2>&1; then
    say "warning: git is not installed; the Git card stays empty until it is." \
        "attention : git n'est pas installé ; la carte Git reste vide tant qu'il manque."
fi

need_cmd tar
TAG=
if [ -n "${SIDETTY_VERSION:-}" ]; then
    TAG="$SIDETTY_VERSION"
    case "$TAG" in
        v*) ;;
        *) TAG="v$TAG" ;;
    esac
fi
if [ -z "$ARCHIVE_FILE" ]; then
    need_cmd curl
    if [ -z "$TAG" ]; then
        LATEST_URL="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest")" \
            || err "failed to resolve the latest release from GitHub" "impossible de trouver la dernière release sur GitHub"
        TAG="${LATEST_URL##*/}"
        case "$TAG" in
            v*) ;;
            *) err "could not determine the latest release tag (got: $TAG)" \
                "impossible de déterminer le tag de la dernière release (reçu : $TAG)" ;;
        esac
    fi
fi

verify_checksum() { # dossier, fichier .sha256
    if command -v sha256sum >/dev/null 2>&1; then
        (cd "$1" && sha256sum -c "$2" >/dev/null 2>&1)
    elif command -v shasum >/dev/null 2>&1; then
        (cd "$1" && shasum -a 256 -c "$2" >/dev/null 2>&1)
    else
        say "warning: sha256sum/shasum not found, skipping checksum verification" \
            "attention : sha256sum/shasum introuvables, somme de contrôle non vérifiée" >&2
    fi
}

mkdir -p "$APP_DIR"
# Temporary folder next to the versions, so that moving the new version into place is a rename.
TMP_DIR="$(mktemp -d "$APP_DIR/.install.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT
trap 'exit 1' INT HUP TERM

if [ -n "$ARCHIVE_FILE" ]; then
    [ -f "$ARCHIVE_FILE" ] || err "$ARCHIVE_FILE not found" "$ARCHIVE_FILE introuvable"
    ARCHIVE_PATH="$ARCHIVE_FILE"
    if [ -f "$ARCHIVE_FILE.sha256" ]; then
        say "Verifying SHA-256 checksum..." "Vérification de la somme SHA-256…"
        verify_checksum "$(dirname "$ARCHIVE_FILE")" "$(basename "$ARCHIVE_FILE").sha256" \
            || err "checksum verification failed for $ARCHIVE_FILE" "somme de contrôle incorrecte pour $ARCHIVE_FILE"
    else
        say "warning: no $ARCHIVE_FILE.sha256 next to the archive, checksum not verified" \
            "attention : pas de $ARCHIVE_FILE.sha256 à côté de l'archive, somme de contrôle non vérifiée" >&2
    fi
else
    ARCHIVE="sidetty-gtk-$TAG.tar.gz"
    BASE_URL="https://github.com/$REPO/releases/download/$TAG"
    say "Downloading the sidetty desktop app $TAG..." "Téléchargement de l'application de bureau sidetty $TAG…"
    curl -fsSL "$BASE_URL/$ARCHIVE" -o "$TMP_DIR/$ARCHIVE" \
        || err "failed to download $BASE_URL/$ARCHIVE (releases before v0.6.0 have no desktop app archive)" \
            "échec du téléchargement de $BASE_URL/$ARCHIVE (les releases d'avant la v0.6.0 n'ont pas d'archive de l'application de bureau)"
    curl -fsSL "$BASE_URL/$ARCHIVE.sha256" -o "$TMP_DIR/$ARCHIVE.sha256" \
        || err "failed to download $BASE_URL/$ARCHIVE.sha256" "échec du téléchargement de $BASE_URL/$ARCHIVE.sha256"
    say "Verifying SHA-256 checksum..." "Vérification de la somme SHA-256…"
    verify_checksum "$TMP_DIR" "$ARCHIVE.sha256" \
        || err "checksum verification failed for $ARCHIVE" "somme de contrôle incorrecte pour $ARCHIVE"
    ARCHIVE_PATH="$TMP_DIR/$ARCHIVE"
fi

mkdir "$TMP_DIR/x"
tar -xzf "$ARCHIVE_PATH" -C "$TMP_DIR/x" || err "could not extract the archive" "impossible d'extraire l'archive"
set -- "$TMP_DIR"/x/*
if [ $# -ne 1 ] || [ ! -d "$1" ]; then
    err "unexpected archive layout" "contenu de l'archive inattendu"
fi
EXTRACTED="$1"
TOP="$(basename "$EXTRACTED")"
case "$TOP" in
    sidetty-gtk-v*) VERSION_TAG="${TOP#sidetty-gtk-}" ;;
    *) err "not a sidetty desktop app archive ($TOP)" "ce n'est pas une archive de l'application de bureau sidetty ($TOP)" ;;
esac
case "$VERSION_TAG" in
    */*|.*|"") err "unexpected archive layout" "contenu de l'archive inattendu" ;;
esac
if [ -n "$TAG" ] && [ "$VERSION_TAG" != "$TAG" ]; then
    err "the archive holds $VERSION_TAG instead of $TAG" "l'archive contient $VERSION_TAG au lieu de $TAG"
fi
for file in install.sh bin/sidetty sidetty/__main__.py; do
    [ -f "$EXTRACTED/$file" ] || err "the archive has no $file" "l'archive n'a pas de $file"
done

# The version running now stays until the next update: its files must not vanish under it.
# That is the linked one, and the one the app's update command names: after an update without
# a restart, the open app still runs the version before the linked one.
# (Reinstalling the same version replaces its files with identical ones.)
PREVIOUS="$(linked_version)" || PREVIOUS=
RUNNING="${SIDETTY_RUNNING_VERSION:-}"
TARGET="$APP_DIR/$VERSION_TAG"
if [ -e "$TARGET" ]; then
    mv "$TARGET" "$TMP_DIR/replaced"
fi
mv "$EXTRACTED" "$TARGET"

# Command, menu entry and icon (gtk/install.sh, run from its final place).
if ! sh "$TARGET/install.sh"; then
    rm -rf "$TARGET"
    if [ -e "$TMP_DIR/replaced" ]; then
        mv "$TMP_DIR/replaced" "$TARGET"
    elif [ -n "$PREVIOUS" ] && [ -x "$APP_DIR/$PREVIOUS/bin/sidetty" ]; then
        # install.sh moves the link last, but never leave it pointing at the removed folder.
        ln -sf "$APP_DIR/$PREVIOUS/bin/sidetty" "$BIN_LINK"
    fi
    exit 1
fi

if [ "$VERSION_TAG" != "$PREVIOUS" ]; then
    for dir in "$APP_DIR"/v*; do
        [ -d "$dir" ] || continue
        name="$(basename "$dir")"
        if [ "$name" != "$VERSION_TAG" ] && [ "$name" != "$PREVIOUS" ] && [ "$name" != "$RUNNING" ]; then
            rm -rf "$dir"
        fi
    done
fi

say "Installed sidetty $VERSION_TAG in $TARGET" "sidetty $VERSION_TAG installé dans $TARGET"
case ":${PATH:-}:" in
    *":$BIN_DIR:"*) ;;
    *)
        say "" ""
        say "Add $BIN_DIR to your PATH to run 'sidetty' from a terminal:" \
            "Ajoute $BIN_DIR à ton PATH pour lancer 'sidetty' depuis un terminal :"
        say "  export PATH=\"$BIN_DIR:\$PATH\"" "  export PATH=\"$BIN_DIR:\$PATH\""
        ;;
esac
