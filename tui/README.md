# sidetty-tui

> The terminal in the middle. Git on the side — a lightweight Linux workspace for coding agents and shell-first workflows.

`sidetty-tui` is a single Rust binary built with `ratatui` and `alacritty_terminal`:
- On a **local Linux desktop** (Wayland or X11, outside SSH), it opens in its own **native borderless window** (~30 MB RAM).
- Over **SSH**, on a Linux console, or with `--tty`, it runs natively inside your existing terminal at **~10 MB RAM** — turning any headless Linux server or cloud VM into a full agentic workspace without heavy remote IDE daemons.

## Install (Linux x86_64 & aarch64)

```sh
# Prebuilt binary (quickest)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | sh

# Or via npx / npm
npx sidetty

# Or via Cargo (prebuilt with cargo-binstall, or compiled from source)
cargo binstall sidetty-tui
cargo install sidetty-tui --locked
```

For a strictly terminal-only build without the native window backend:

```sh
cargo install sidetty-tui --locked --no-default-features
```

## Documentation

- Main README & screenshots: [github.com/LambertMondo/sidetty](https://github.com/LambertMondo/sidetty) ([français](https://github.com/LambertMondo/sidetty/blob/main/README.fr.md))
- Build & CLI options: [docs/build-tui.md](https://github.com/LambertMondo/sidetty/blob/main/docs/build-tui.md) ([français](https://github.com/LambertMondo/sidetty/blob/main/docs/build-tui.fr.md))
- Agents panel & launcher protocol: [docs/agents.md](https://github.com/LambertMondo/sidetty/blob/main/docs/agents.md) ([français](https://github.com/LambertMondo/sidetty/blob/main/docs/agents.fr.md))
