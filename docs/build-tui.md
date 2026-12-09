# Building the terminal flavour (Rust)

[Français](build-tui.fr.md)

`sidetty-tui` is a single binary. On a local Linux desktop (Wayland or X11,
outside SSH), it opens by default in its own **native borderless window** that
draws the `ratatui` grid directly. Over SSH, on a Linux console (`/dev/tty*`), or
with `--tty`, it runs inside your usual terminal (Ptyxis, GNOME Terminal, Kitty,
Alacritty, WezTerm, foot…).

## Quick install (prebuilt binaries)

Each [release](https://github.com/LambertMondo/sidetty/releases) ships prebuilt
`sidetty-tui` binaries for Linux `x86_64` and `aarch64`:

```sh
# 1-line installer (downloads latest release & verifies SHA-256)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | sh

# Or run / install via npm (optionalDependencies, no postinstall script)
npx sidetty
# npm install -g sidetty

# Or via Cargo (prebuilt with cargo-binstall) / Nix
cargo binstall sidetty-tui
# nix run github:LambertMondo/sidetty
```

Or download a tarball manually from [Releases](https://github.com/LambertMondo/sidetty/releases):

```sh
tar xzf sidetty-tui-*-x86_64-linux.tar.gz   # or aarch64-linux.tar.gz
install -Dm755 sidetty-tui ~/.local/bin/sidetty-tui
```

## Build from source

**Requirements**

- Rust **1.85** or newer (edition 2024). Check with `rustc --version`.
  LTS distributions often package an older version (for instance Ubuntu 24.04
  ships 1.75); the simplest way to get a current toolchain is
  [rustup](https://rustup.rs):

  ```sh
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  . "$HOME/.cargo/env"
  ```

  `-y` lets `rustup` install alongside an older distribution-packaged Rust in
  `/usr/bin`; sourcing `$HOME/.cargo/env` (or opening a new shell) puts
  `~/.cargo/bin` first in `PATH`.
- A C compiler/linker (`cc`, e.g. `build-essential` on Ubuntu/Debian, `gcc` on
  Fedora, `base-devel` on Arch) to link the binary.
- `git` at runtime.
- No extra development libraries: Wayland/X11 are loaded dynamically at runtime
  (`dlopen`), text rendering (`cosmic-text`) and clipboard handling are pure Rust,
  with OSC 52 as a fallback in `--tty` mode. For a strictly terminal-only binary
  (without the `window` feature), build with
  `cargo build --release --locked --no-default-features`.

**Build**

```sh
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/tui
cargo build --release --locked
./target/release/sidetty-tui
```

**Install**

```sh
# For your user (~/.local/bin):
install -Dm755 target/release/sidetty-tui ~/.local/bin/sidetty-tui

# Or system-wide (/usr/local/bin):
sudo install -Dm755 target/release/sidetty-tui /usr/local/bin/sidetty-tui

# Or via Cargo (~/.cargo/bin):
cargo install --locked --path .
```

Make sure `~/.local/bin` (or `~/.cargo/bin`) is in your `PATH`, then verify:

```sh
sidetty-tui --version
```

**Tests**

```sh
cargo test --locked
```

## Native borderless window and CLI options

By default, when `$WAYLAND_DISPLAY` or `$DISPLAY` is set (and outside SSH),
`sidetty-tui` opens its own titlebar-free window detached (`setsid`) and
automatically closes the calling interactive shell if it is standalone (never
touching `tmux`, an IDE terminal, SSH, Sidetty itself, or a shell with other
running jobs).

```sh
sidetty-tui                     # auto: borderless window on desktop, terminal over SSH/console
sidetty-tui --window            # force native borderless window
sidetty-tui --tty               # force classic terminal mode inside the current terminal
sidetty-tui --keep-terminal     # detach window without closing the calling terminal
sidetty-tui --foreground        # stay attached to the calling process (no detach)
sidetty-tui --replace-terminal  # explicitly close the parent shell once the window is ready
sidetty-tui shell-init bash     # print an optional shell wrapper function (bash, zsh or fish)
```

In borderless window mode:
- **Move window**: drag the empty area of the top tab bar or the bottom status bar (or `Super + drag`).
- **Maximize / restore**: double-click the empty area of the top tab bar.
- **Resize**: drag any of the 4 edges or 4 corners.
- **Fullscreen / zoom / clipboard**: `F11`, `Ctrl++` / `Ctrl+-` / `Ctrl+0`, `Ctrl+Shift+C` / `Ctrl+Shift+V` (`Shift+Insert`).
- **Font**: uses `font` from `~/.config/sidetty/config.toml` (e.g. `font = "JetBrains Mono 11"`), falling back to GNOME's `monospace-font-name` or system monospace.

## Terminal mode (`--tty`)

- **Colours**: by default sidetty-tui uses your terminal's palette. The other
  themes need 24-bit colour (truecolor), which all modern terminals support.
- **Shortcuts**: sidetty-tui uses **Alt+Shift+letter** and **Ctrl+Space**. If
  your terminal binds one of those, change it there, or use the command palette
  and the clickable buttons (◫ right, ⊟ below, ☰ commands).
- **Mouse**: sidetty-tui captures the mouse (clicks, wheel, resizing by dragging,
  selection). Hold **Shift** to use your terminal's own selection instead.
- **Copying**: selected text goes to the desktop clipboard through X11/XWayland.
  On a Wayland session without XWayland, sidetty sends OSC 52 to your terminal,
  which copies it if it supports OSC 52.

## Layout

```
tui/
  Cargo.toml
  src/
    main.rs      entry point, borderless window / terminal dispatch and TTY loop
    launch.rs    CLI parsing, desktop/SSH detection, detach (`setsid`) and calling-shell handoff
    window/      native borderless window (`winit`, `softbuffer`, `cosmic-text`, procedural glyphs, input)
    app.rs       state, keyboard, mouse, palette, background git operations
    ui.rs        drawing: sidebar, tabs, terminals, dialogs, diffs
    pane.rs      embedded terminal (PTY + Alacritty emulator), selection
    keys.rs      keys and mouse → sequences sent to programs
    layout.rs    split tree (n resizable panes per level)
    links.rs     URL, file path and commit id detection, hint labels
    git.rs       calls to git and parsing of their output
    agents.rs    agent discovery, log parsing and conversation rendering
    agent_cli.rs `sidetty-tui agent` launcher for background CLIs
    files.rs     directory listing, git-ignored paths, Markdown discovery, preview reader
    markdown.rs  Markdown parser (pulldown-cmark) and ratatui renderer
    graph.rs     commit graph drawn with box characters
    config.rs    reads and updates ~/.config/sidetty/config.toml
    setup.rs     first-run setup assistant state and logic
    state.rs     persistent UI state (~/.config/sidetty/tui-state.json)
    themes.rs    reads assets/themes.toml (symlink to ../themes/themes.toml, built into the binary)
    i18n.rs      reads assets/i18n/ (symlinks to ../i18n/, built into the binary)
    util.rs      paths, relative dates, environment scrubbing, clipboard
    logo.rs      the logo drawn in empty spaces
```
