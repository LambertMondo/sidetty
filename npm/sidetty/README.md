# sidetty

> The terminal in the middle. Git on the side — a lightweight Linux workspace for coding agents and shell-first workflows.

This npm package distributes the prebuilt native **`sidetty-tui`** Rust binary for Linux (`x86_64` and `aarch64`) via `optionalDependencies` (no `postinstall` scripts, no Rust toolchain required).

## Quick Start

```sh
# Try immediately without global install
npx sidetty

# Or install globally: this adds the `sidetty-tui` command
npm install -g sidetty
sidetty-tui
```

The package installs only `sidetty-tui`. The `sidetty` command belongs to the GTK 4 desktop app, which has its own installer.

On a local Linux desktop (Wayland or X11, outside SSH), `sidetty-tui` opens in its own **native borderless window** (~30 MB RAM). Over **SSH** or with `--tty`, it runs inside your existing terminal at **~10 MB RAM**.

```sh
npx sidetty --tty                 # run inside the current terminal
npx sidetty ~/proj-a ~/proj-b     # open multiple projects
```

> **Note:** `sidetty` currently supports **Linux (`x86_64` and `aarch64`)**. For the GTK 4 desktop app or full documentation, see [github.com/LambertMondo/sidetty](https://github.com/LambertMondo/sidetty).
