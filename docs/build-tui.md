# Building the terminal flavour (Rust)

[Français](build-tui.fr.md)

`sidetty-tui` is a single binary. It runs inside your usual terminal (Ptyxis,
GNOME Terminal, Kitty, Alacritty, WezTerm, foot…) and takes over the whole
screen, like a full-screen terminal application.

## Download a binary

Each [release](https://github.com/LambertMondo/sidetty/releases) ships a
`sidetty-tui` binary for Linux x86_64:

```sh
tar xzf sidetty-tui-*-x86_64-linux.tar.gz
install -Dm755 sidetty-tui ~/.local/bin/sidetty-tui
```

## Build from source

**Requirements**

- Rust **1.85** or newer (edition 2024). The simplest way to get it is
  [rustup](https://rustup.rs). Some distributions also package a recent enough
  `cargo`.
- `git` at runtime.
- No other system library: the clipboard goes through X11/XWayland in pure Rust,
  with OSC 52 as a fallback.

**Build**

```sh
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/tui
cargo build --release
./target/release/sidetty-tui
```

**Install**

```sh
install -Dm755 target/release/sidetty-tui ~/.local/bin/sidetty-tui
# or
cargo install --path .
```

**Tests**

```sh
cargo test
```

## Your terminal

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
    main.rs     main loop (events, rendering capped at 60 frames per second)
    app.rs      state, keyboard, mouse, palette, background git operations
    ui.rs       drawing: sidebar, tabs, terminals, dialogs, diffs
    pane.rs     embedded terminal (PTY + Alacritty emulator), selection
    keys.rs     keys and mouse → sequences sent to programs
    layout.rs   split tree (n resizable panes per level)
    git.rs      calls to git and parsing of their output
    files.rs    directory listing, git-ignored paths, Markdown discovery, preview reader
    markdown.rs Markdown parser (pulldown-cmark) and ratatui renderer
    graph.rs    commit graph drawn with box characters
    config.rs   reads and updates ~/.config/sidetty/config.toml
    setup.rs    first-run setup assistant state and logic
    state.rs    persistent UI state (~/.config/sidetty/tui-state.json)
    themes.rs   reads ../themes/themes.toml (built into the binary)
    i18n.rs     reads ../i18n/ (translations and commit prompts, built into the binary)
    logo.rs     the logo drawn in empty spaces
```
