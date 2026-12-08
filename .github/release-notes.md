**sidetty v0.5.0** — *The terminal in the middle. Git on the side.*

This release introduces a **native borderless window backend** for `sidetty-tui` on local Linux desktops (while keeping ~10 MB pure terminal mode over SSH / `--tty`) and adds **one-line installation & multi-architecture Linux distribution** (`x86_64` and `aarch64`).

---

## Highlights

### Native borderless window & detached launch (`sidetty-tui`)
- **Zero-chrome native window on desktop:** on Wayland or X11 (outside SSH), `sidetty-tui` now opens by default in its own titlebar-free window (~30 MB RAM) rendering the `ratatui` grid directly via `winit`, `softbuffer`, and `cosmic-text` — with pixel-exact procedural Box Drawing, Block Elements, and Braille glyphs, shared `font` support from `config.toml`, and native Wayland clipboard (`smithay-clipboard`).
- **Seamless shell handoff:** when started from a standalone interactive shell, `sidetty-tui` detaches cleanly (`setsid`) and closes the calling shell once the window is ready (never touching `tmux`, `zellij`, `screen`, IDE terminals, SSH, Sidetty itself, or shells with background jobs).
- **Flexible launch modes:**
  - `sidetty-tui` — auto: borderless window on desktop, terminal over SSH/console
  - `sidetty-tui --window` / `--tty` — force native window or classic terminal mode
  - `sidetty-tui --keep-terminal` / `--foreground` / `--replace-terminal` — fine-grained detach control
  - `sidetty-tui shell-init bash|zsh|fish` — optional shell wrapper
- **Window controls:** drag empty tab bar or status bar to move, double-click empty tab bar to maximize/restore, drag any edge/corner to resize, `F11` fullscreen, `Ctrl++` / `Ctrl+-` / `Ctrl+0` zoom, `Ctrl+Shift+C` / `Ctrl+Shift+V` clipboard.
- **No extra build-time libraries:** Wayland/X11 are loaded via `dlopen`. Build a strictly terminal-only binary with `cargo build --release --locked --no-default-features`.

### Remote Development & SSH
- Because `sidetty-tui` runs inside any terminal at **~10 MB of RAM**, it works natively over SSH — turning a headless Linux server or cloud VM into a full agentic workspace without heavy remote IDE daemons or file-syncing tunnels.

### Multi-arch Linux releases & one-line installation
- **Linux `x86_64` and `aarch64` binaries** built automatically on every release.
- **1-line `curl | sh` installer** (`install.sh`) with automatic architecture detection and SHA-256 verification.
- **npm / `npx` distribution** (`sidetty` + `sidetty-linux-x64` / `sidetty-linux-arm64` via `optionalDependencies`, no `postinstall` scripts).
- **crates.io & `cargo-binstall` packaging** (`tui/assets/` symlinks + `[package.metadata.binstall]`).
- **Nix Flake** (`flake.nix`) for `nix run github:LambertMondo/sidetty`.

---

## Install / Upgrade (Linux `x86_64` & `aarch64`)

### `sidetty-tui` (Rust — native borderless window on desktop, ~10 MB terminal over SSH)

```sh
# 1-line installer (recommended, SHA-256 verified)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | sh

# Or via npm / npx
npx sidetty
# npm install -g sidetty

# Or via Cargo / Nix
cargo binstall sidetty-tui
# cargo install sidetty-tui --locked
# nix run github:LambertMondo/sidetty
```

Or download `sidetty-tui-v0.5.0-<arch>-linux.tar.gz` (and `.sha256`) from the assets below:

```sh
sha256sum -c sidetty-tui-v0.5.0-x86_64-linux.tar.gz.sha256
tar xzf sidetty-tui-v0.5.0-x86_64-linux.tar.gz
install -Dm755 sidetty-tui ~/.local/bin/sidetty-tui
sidetty-tui --version
```

### `sidetty` (Desktop app — Python, GTK 4, libadwaita, VTE)

```sh
# Ubuntu 24.04+ / Debian 13+ (see docs/build-gtk.md for Fedora & Arch)
sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91 python3-pygments
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/gtk && ./install.sh
```

If already installed via `./install.sh`, simply run `git pull` in your clone.

---

**Full Changelog:** https://github.com/LambertMondo/sidetty/compare/v0.4.0...v0.5.0
