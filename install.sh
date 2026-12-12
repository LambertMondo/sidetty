#!/bin/sh
# Install or update sidetty-tui on Linux (x86_64 or aarch64) from GitHub Releases.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | sh
#
# Optional environment variables:
#   SIDETTY_VERSION      Release tag to install (e.g. v0.5.0). Defaults to latest.
#   SIDETTY_INSTALL_DIR  Destination directory. Defaults to "$HOME/.local/bin".
#
# Uninstall:
#   curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | sh -s -- --uninstall

set -eu

REPO="LambertMondo/sidetty"
BIN_NAME="sidetty-tui"
INSTALL_DIR="${SIDETTY_INSTALL_DIR:-$HOME/.local/bin}"

say() {
    printf '%s\n' "$*"
}

err() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || err "required command not found: $1"
}

if [ "${1:-}" = "--uninstall" ]; then
    target="$INSTALL_DIR/$BIN_NAME"
    if [ -e "$target" ]; then
        rm -f "$target"
        say "Removed $target (your settings remain in ~/.config/sidetty)."
    else
        say "$target is not installed."
    fi
    # Hidden .desktop entry and icon written by the sidetty-tui window (taskbar icon).
    data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
    rm -f "$data_home/applications/io.github.LambertMondo.SidettyTui.desktop" \
        "$data_home/icons/hicolor/scalable/apps/io.github.LambertMondo.SidettyTui.svg"
    exit 0
fi

if [ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ]; then
    say "Install sidetty-tui (Linux x86_64 / aarch64) into \$SIDETTY_INSTALL_DIR (default: ~/.local/bin)."
    say "Options:"
    say "  --uninstall  Remove sidetty-tui from \$SIDETTY_INSTALL_DIR"
    say "Environment:"
    say "  SIDETTY_VERSION      Tag to install (default: latest release)"
    say "  SIDETTY_INSTALL_DIR  Install directory (default: \$HOME/.local/bin)"
    exit 0
fi

OS="$(uname -s)"
if [ "$OS" != "Linux" ]; then
    err "sidetty-tui currently supports Linux only (detected: $OS). See https://github.com/$REPO"
fi

RAW_ARCH="$(uname -m)"
case "$RAW_ARCH" in
    x86_64|amd64) ARCH="x86_64" ;;
    aarch64|arm64) ARCH="aarch64" ;;
    *) err "unsupported Linux architecture: $RAW_ARCH (supported: x86_64, aarch64)" ;;
esac

need_cmd curl
need_cmd tar

if [ -n "${SIDETTY_VERSION:-}" ]; then
    TAG="$SIDETTY_VERSION"
    case "$TAG" in
        v*) ;;
        *) TAG="v$TAG" ;;
    esac
else
    LATEST_URL="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest")" \
        || err "failed to resolve latest release from GitHub"
    TAG="${LATEST_URL##*/}"
    case "$TAG" in
        v*) ;;
        *) err "could not determine latest release tag (got: $TAG)" ;;
    esac
fi

ARCHIVE="${BIN_NAME}-${TAG}-${ARCH}-linux.tar.gz"
CHECKSUM="${ARCHIVE}.sha256"
BASE_URL="https://github.com/$REPO/releases/download/$TAG"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT INT HUP TERM

say "Downloading $BIN_NAME $TAG ($ARCH-linux)..."
curl -fsSL "$BASE_URL/$ARCHIVE" -o "$TMP_DIR/$ARCHIVE" \
    || err "failed to download $BASE_URL/$ARCHIVE"
curl -fsSL "$BASE_URL/$CHECKSUM" -o "$TMP_DIR/$CHECKSUM" \
    || err "failed to download $BASE_URL/$CHECKSUM"

say "Verifying SHA-256 checksum..."
if command -v sha256sum >/dev/null 2>&1; then
    (cd "$TMP_DIR" && sha256sum -c "$CHECKSUM" >/dev/null) \
        || err "checksum verification failed for $ARCHIVE"
elif command -v shasum >/dev/null 2>&1; then
    (cd "$TMP_DIR" && shasum -a 256 -c "$CHECKSUM" >/dev/null) \
        || err "checksum verification failed for $ARCHIVE"
else
    say "warning: sha256sum/shasum not found, skipping checksum verification" >&2
fi

tar -xzf "$TMP_DIR/$ARCHIVE" -C "$TMP_DIR"
[ -f "$TMP_DIR/$BIN_NAME" ] || err "archive did not contain $BIN_NAME"

mkdir -p "$INSTALL_DIR"
# Atomic replacement so a running sidetty-tui binary is not corrupted in place.
cp "$TMP_DIR/$BIN_NAME" "$INSTALL_DIR/.${BIN_NAME}.tmp.$$"
chmod 755 "$INSTALL_DIR/.${BIN_NAME}.tmp.$$"
mv -f "$INSTALL_DIR/.${BIN_NAME}.tmp.$$" "$INSTALL_DIR/$BIN_NAME"

say "Installed $INSTALL_DIR/$BIN_NAME ($("$INSTALL_DIR/$BIN_NAME" --version 2>/dev/null || printf '%s' "$TAG"))"

case ":${PATH:-}:" in
    *":$INSTALL_DIR:"*) ;;
    *)
        say ""
        say "Add $INSTALL_DIR to your PATH to run '$BIN_NAME' from anywhere:"
        say "  export PATH=\"$INSTALL_DIR:\$PATH\""
        ;;
esac
