<div align="center">
<img width="547" height="162" alt="Capture d’écran du 2026-11-28 00-53-44" src="https://github.com/user-attachments/assets/23e8427b-d240-4aaa-8a00-f484ce483987" />

  <h1>sidetty</h1>
  <p>The terminal in the middle. Git on the side - a lightweight Linux workspace for coding agents and shell-first workflows.</p>

  <!-- Badges -->
  <a href="https://github.com/LambertMondo/sidetty/actions/workflows/ci.yml"><img src="https://github.com/LambertMondo/sidetty/actions/workflows/ci.yml/badge.svg" alt="Build Status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-8b5cf6" alt="License"></a>
  <a href="https://github.com/LambertMondo/sidetty/releases"><img src="https://img.shields.io/github/v/release/LambertMondo/sidetty?display_name=tag" alt="Version"></a>
  <img src="https://img.shields.io/badge/platform-Linux-f97316" alt="Platform: Linux">
  <a href="README.fr.md"><img src="https://img.shields.io/badge/lire_en-français-555" alt="Français"></a>
</div>

<br />

<p align="center"><img src="docs/screenshots/demo.gif" alt="sidetty-tui in action: splits, live Git, Claude-drafted commit, Markdown preview, agents, palette and themes" width="960"></p>

<!-- Visual Demo: both flavours side by side -->
| **sidetty** (Desktop app — GTK 4) | **sidetty-tui** (100% terminal - Rust) |
| :---: | :---: |
| ![sidetty desktop app](docs/screenshots/gui-dark.png) | ![sidetty-tui inside a terminal](docs/screenshots/tui-overview.png) |

[![sidetty — Featured on Builderswave](https://api.builderswave.com/v1/products/e9590a45-f0cc-4739-af2b-f6a11c3f2a84/badge.svg?theme=light)](https://builderswave.com/product/sidetty)

## Table of Contents
- [Features](#features)
- [Getting Started](#getting-started)
- [Usage & Shortcuts](#usage--shortcuts)
- [Remote Development & SSH](#remote-development--ssh)
- [Configuration](#configuration)
- [Good to Know](#good-to-know)
- [Contributing](#contributing)
- [Acknowledgements](#acknowledgements)
- [License](#license)

## Features

- **Real terminals at the centre:** Tabs, unlimited right/down splits, zoomed panes, history search, clickable URLs/file paths/commit ids, keyboard link hints (`Alt+Shift+U`), and per-project session restore (`claude --continue` pre-filled where Claude Code was running).
- **Live Git tree & commit graph:** Auto-refreshing status, staging/discarding, diffs side by side or in one column (coloured code, changed words highlighted), branch picker, merge/rebase/stash, commit graph, and optional AI-drafted commit messages.
- **Agents panel & live Markdown preview:** Automatic zero-setup tracking for Claude Code sub-agents, a built-in launcher (`sidetty-tui agent`) for other CLIs (`agy`, `codex exec`…), and a read-only preview column that live-reloads Markdown and files as agents write them.
- **One feature set, two flavours:** Shared `Alt+Shift` shortcuts, command palette (`Ctrl+Space` or `Alt+Shift+X`), themes, EN/FR translations, and `~/.config/sidetty/config.toml`.

| | **sidetty** (desktop app) | **sidetty-tui** (Rust: borderless window or terminal) |
| :--- | :--- | :--- |
| **Runs** | In its own window (GTK 4) | Native borderless window on desktop, or inside your terminal (SSH / `--tty`) |
| **Built with** | Python, GTK 4, libadwaita, VTE | Rust, ratatui, alacritty_terminal, winit, softbuffer, cosmic-text |
| **Memory** | ~145 MB | **~30 MB** (window) · **~10 MB** (`--tty`) |
| **Platform** | Linux | Linux |

<details>
<summary><strong>Screenshots:</strong> diffs, agents, Markdown preview, command palette, and shared themes</summary>

| | |
| :---: | :---: |
| ![Diff and light theme (desktop)](docs/screenshots/gui-light-diff.png)<br>*Diff & light theme (desktop)* | ![Command palette (desktop)](docs/screenshots/gui-palette.png)<br>*Command palette (desktop)* |
| ![Diff in the terminal flavour](docs/screenshots/tui-diff.png)<br>*Diff in the terminal flavour* | ![Catppuccin theme in TUI](docs/screenshots/tui-theme.png)<br>*Catppuccin Mocha theme (TUI)* |
| ![Agent discussion and its report in the preview column (TUI)](docs/screenshots/tui-agents.png)<br>*Agent discussion & live Markdown preview (TUI)* | ![Agent discussion (desktop)](docs/screenshots/gui-agents.png)<br>*Agent discussion (desktop)* |
| ![Markdown tab and preview column (TUI)](docs/screenshots/tui-markdown.png)<br>*Markdown tab & preview column (TUI)* | ![Command palette (TUI)](docs/screenshots/tui-palette.png)<br>*Command palette (TUI)* |

</details>

## Getting Started

### Prerequisites
- **Linux** (`x86_64` or `aarch64`) and **`git`** at runtime
- **Rust flavour (`sidetty-tui`):** no extra runtime dependencies for prebuilt binaries (Rust **1.85+** and `cc` only if building from source)
- **Desktop app (`sidetty`):** Python **3.11+**, GTK **4.12+**, libadwaita **1.5+**, VTE for GTK 4 (`Vte-3.91`), PyGObject, and pycairo

### Installation

The two flavours install separately: each release ships `sidetty-tui` (one binary per architecture) and the desktop app (`sidetty-gtk-v*.tar.gz`) as separate downloads, so you only get the one you use.

**Rust flavour (`sidetty-tui`)** — prebuilt binaries for Linux `x86_64` & `aarch64` ([full build & CLI guide](docs/build-tui.md) · [français](docs/build-tui.fr.md)):

```sh
# 1-line installer (downloads latest GitHub Release & verifies SHA-256)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | sh

# Or run / install via npm (no Rust toolchain needed)
npx sidetty
# npm install -g sidetty   # adds the sidetty-tui command

# Or via Cargo (prebuilt with cargo-binstall, or compiled from source) / Nix
cargo binstall sidetty-tui
# cargo install sidetty-tui --locked
# nix run github:LambertMondo/sidetty
```

<details>
<summary><strong>Build from source or download from Releases</strong></summary>

Download `sidetty-tui-v*-<arch>-linux.tar.gz` from [Releases](https://github.com/LambertMondo/sidetty/releases), or build from source:
```sh
# If your distro's rustc is older than 1.85 (e.g. Ubuntu 24.04 ships 1.75):
# curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y && . "$HOME/.cargo/env"

git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/tui
cargo build --release --locked
install -Dm755 target/release/sidetty-tui ~/.local/bin/sidetty-tui
sidetty-tui --version
```

</details>

**Desktop app (`sidetty`)** — one small archive for every architecture; GTK 4, libadwaita and VTE come from your distribution ([full guide, Fedora & Arch](docs/build-gtk.md) · [français](docs/build-gtk.fr.md)):

```sh
# Dependencies on Ubuntu 24.04+ / Debian 13+
sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91 python3-pygments

# 1-line installer (downloads only the desktop app from the latest GitHub Release & verifies SHA-256)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh
# Uninstall: curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh -s -- --uninstall
```

<details>
<summary><strong>Run the desktop app from a clone (contributors)</strong></summary>

```sh
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/gtk && ./install.sh   # the `sidetty` command runs the clone: `git pull` updates it
```

</details>

## Usage & Shortcuts

```sh
sidetty                                     # desktop app: reopen saved projects
sidetty .                                   # desktop app: add or reopen current folder
sidetty-tui                                 # native borderless window on desktop (closes calling shell); terminal over SSH
sidetty-tui --keep-terminal                 # borderless window while keeping the calling terminal open
sidetty-tui --tty                           # force classic terminal mode inside the current terminal
sidetty-tui ~/proj-a ~/proj-b               # open multiple projects at once
sidetty-tui agent --name "Review" -- <cmd>  # wrap a background CLI for the Agents panel (or: sidetty agent)
```

| Action | Shortcut |
| :--- | :--- |
| **Command palette** | `Ctrl+Space` / `Alt+Shift+X` |
| **Split right / below** | `Alt+Shift+D` / `Alt+Shift+E` |
| **New tab / close pane / zoom** | `Alt+Shift+T` / `Alt+Shift+W` / `Alt+Shift+Z` |
| **Navigate panes / tabs** | `Alt+Shift+Arrows` / `Alt+Shift+N` · `P` |
| **Label links, paths & commits** | `Alt+Shift+U` (`Ctrl+click` with mouse) |
| **Agents / Git / Files / Sidebar** | `Alt+Shift+A` / `G` / `F` / `B` |
| **Quick open / search project** | `Alt+Shift+L` / `Alt+Shift+M` |
| **Help / quit** | `Alt+Shift+H` / `Alt+Shift+Q` |

<details>
<summary><strong>All shortcuts & mouse controls</strong> (Terminal, Git panel, Markdown preview)</summary>

#### Terminal shortcuts & mouse
| Action | Input |
| :--- | :--- |
| Search terminal history | `Alt+Shift+S` |
| Quick open file (`:line`) / search in project | `Alt+Shift+L` / `Alt+Shift+M` (`Enter` / `Alt+Enter` via `path_links`, `Ctrl+R` regex) |
| Scroll history | `Shift+PgUp` / `Shift+PgDn` · `Shift+Home` / `Shift+End` · Wheel |
| New line in Claude Code (while running) | `Shift+Enter` (or `Alt+Enter`) |
| Enlarge / shrink the Projects panel | Drag the bottom edge or use `Alt+Shift+J` / `Alt+Shift+K`. The height is saved. To reset it, choose “View: auto-size Projects panel” in the command palette. |
| Next / previous project / add project | `Alt+Shift+PgDn` / `Alt+Shift+PgUp` / `Alt+Shift+O` |
| Focus commit message / refresh git | `Alt+Shift+C` / `Alt+Shift+R` |
| Select text / word / line / extend (terminal, preview, diff, agent log) | Drag / Double-click / Triple-click / `Shift+click` |
| Select inside mouse-aware apps (`vim`, `claude`) | `Shift+drag` |
| Open URL, file path (`:line:col`), or commit | `Ctrl+click` (preview or editor via `path_links`) |
| Terminal menu (incl. *Open in editor* on paths) / paste selection | Right-click (`Shift+right-click` in mouse apps) / Middle-click |
| Rename / reorder a tab | Double-click / Drag the tab |
| Project menu (new terminal, open a file, search, worktrees, remove) | Right-click a project (`Space` or `Shift+F10` in the list) |
| Borderless window (`sidetty-tui`): move / maximize / resize | Drag empty tab bar space or status bar · Double-click empty tab bar · Drag window edges |
| Borderless window (`sidetty-tui`): minimize / maximize / window menu | `─` / `□` at the right of the tab bar · Right-click empty tab bar space or the status bar |
| Borderless window (`sidetty-tui`): fullscreen / zoom / copy · paste | `F11` · `Ctrl++` / `Ctrl+-` / `Ctrl+0` · `Ctrl+Shift+C` / `Ctrl+Shift+V` |

#### Git panel (`Alt+Shift+G`, `Esc` to return to terminal)
| Key | Action |
| :--- | :--- |
| `Tab` · `↑` `↓` · `Enter` | Next section · move · open (project, diff, file, commit) |
| `e` | Open the selected file or diff in your editor (first changed line for Git changes) |
| `-` | Collapse or expand the focused card |
| `t` · `T` · `←` `→` | Switch tab (Changes / Files / Markdown) · collapse / expand folder |
| `Space` (or `s`) · `u` · `a` · `A` | Stage / unstage · unstage · stage all · unstage all |
| `x` · `X` | Discard file changes · discard all changes (with confirmation) |
| `c` · `m` · `g` | Commit message · amend · AI-drafted commit message |
| `p` · `P` · `f` · `y` | Push · pull · fetch · sync |
| `b` · `z` · `Z` | Branches · stash · stash pop |

#### Preview column (`Alt+Shift+→` from rightmost terminal, or click)
| Key | Action |
| :--- | :--- |
| `↑` `↓` · `j` `k` · `PgUp` `PgDn` · `Space` | Scroll line / page |
| `Home` · `End` · `g` `G` | Top / bottom (follows end as file grows) |
| `e` | Open the displayed file in your editor (visible or targeted line for plain text) |
| `Esc` · `q` · `Alt+Shift+←` | Close preview · back to terminal |

#### Diff tab (also with the buttons above the diff)
| Key | Action |
| :--- | :--- |
| `n` · `p` (or `}` · `{`) | Next · previous changed block |
| `v` | Side by side or one column (one column when there is not enough room) |
| `e` | Open the file in your editor at the first changed line |

</details>

## Remote Development & SSH

Because **`sidetty-tui` runs inside any terminal at ~10 MB of RAM**, it works natively over SSH—turning a headless Linux server or cloud VM into a full agentic workspace without installing heavy remote IDE daemons or file-syncing tunnels.

* **Offload heavy compute:** Run coding agents (`claude`, `codex exec`, `agy`), compilers, and test suites on a remote server from a low-powered laptop or tablet.
* **Zero server bloat:** No background indexing servers, Node.js runtimes, or multi-gigabyte binaries to deploy—just the single `sidetty-tui` binary.
* **Live agent & Git visibility:** Watch the file tree, diffs, and Markdown preview column update in real time while background agents (`sidetty-tui agent`) edit files on the server.
* **Built-in editor & previews:** Inspect files in the read-only preview column or press `e` to edit directly on the server with `nano` or Helix—no `sshfs` mounts required.

```bash
# Connect to your server inside tmux/screen so agents survive disconnects
ssh user@your-server -t "tmux new -As sidetty"

# Launch sidetty-tui in your project folder
sidetty-tui ~/my-project
```

## Configuration

Optional settings live in `~/.config/sidetty/config.toml` (shared by both flavours), alongside `SIDETTY_NO_SETUP`:

| Setting / Variable | Flavour | Description | Default |
| :--- | :--- | :--- | :--- |
| `scrollback` | Both | Terminal scrollback buffer lines | `10000` |
| `shell` | Both | Shell binary to launch | Login shell |
| `language` | Both | Interface language (`"auto"`, `"fr"`, `"en"`) | `"auto"` |
| `poll_interval` | Both | Seconds between background git polls while focused (`1` to `3600`) | `3` |
| `agents` | Both | Enable the Agents panel, scanning, and env vars | `true` |
| `agents_retention_days` | Both | Days to keep finished generic agent logs (min `1`) | `7` |
| `notifications` | Both | Alerts for the active project (`"active"`), all projects (`"all"`) or none (`"off"`) | `"active"` |
| `restore_session` | Both | Restore terminal tabs, splits, and folders on restart | `true` |
| `commit_message_command` | Both | Command (string or list) receiving prompt + diff on stdin | Claude Haiku / unset |
| `editor` | Both | Editor command (string, list, or `{file}:{line}:{col}` template) | `$VISUAL` › `$EDITOR` › sidetty's Helix › `nano` › `hx` |
| `editor_placement` | Both | Where to open the editor: `"split"` (right) or `"tab"` (new tab) | `"split"` |
| `editor_reuse` | Both | Reuse the project's running editor instead of opening a new pane | `true` |
| `path_links` | Both | Action for `Ctrl+click`, lowercase hints, quick open and search: `"preview"` or `"editor"` | `"preview"` |
| `syntax_highlight` | Both | Syntax colouring in the preview (`false` = plain text) | `true` |
| `helix_download` | Both | Download the official Helix when no editor is found (`false` = open a terminal with your system's install command) | `true` |
| `diff_side_by_side` | Both | Show diffs side by side (before \| after) when there is room (`false` = one column) | `true` |
| `[[commands]]` | Both | Custom commands for the palette (`name`, `run`, optional `placement`: `"tab"` or `"split"`) | None |
| `worktree_prefill` | Both | Command pre-filled without Enter in the first terminal of a newly created worktree (e.g. `"claude"`) | Unset |
| `check_updates` | Both | Check GitHub once a day for a new release and show it in a corner (`false` = never) | `true` |
| `nested_launch` | Both | `sidetty-tui` launched from a sidetty terminal: `"ask"`, `"here"` (run it in that terminal) or `"window"` (open its own window) | `"ask"` |
| `font` | Both | Monospace font (e.g. `"JetBrains Mono 12"`; used by GTK and the borderless window) | System monospace |
| `theme` | Desktop | Window theme: `"system"`, `"dark"`, or `"light"` | `"system"` |
| `SIDETTY_NO_SETUP` | Both (env) | Any non-empty value skips the first-run setup assistant | Unset |

<details>
<summary><strong>Example <code>~/.config/sidetty/config.toml</code></strong></summary>

```toml
font = "JetBrains Mono 12"     # desktop app and sidetty-tui borderless window
scrollback = 10000             # both flavours
shell = "/usr/bin/zsh"         # both flavours
theme = "system"               # desktop app only: "system", "dark" or "light"
language = "auto"              # both flavours: "auto" (system), "fr" or "en"
poll_interval = 3              # both flavours (1 to 3600)
agents = true                  # both flavours
agents_retention_days = 7      # both flavours (min: 1)
notifications = "active"       # both flavours: "active", "all" or "off"
restore_session = true         # both flavours
# commit_message_command = "codex exec -"
# commit_message_command = ["codex", "exec", "-"]
# editor = "nano"                # both flavours: string, list, or template with {file}/{line}/{col}
editor_placement = "split"     # both flavours: "split" or "tab"
editor_reuse = true            # both flavours
path_links = "preview"         # both flavours: "preview" or "editor"
syntax_highlight = true        # both flavours
helix_download = true          # both flavours
diff_side_by_side = true       # both flavours
# worktree_prefill = "claude"  # both flavours: pre-filled without Enter in a new worktree
check_updates = true           # both flavours
nested_launch = "ask"          # both flavours: "ask", "here" or "window"

# [[commands]]
# name = "Docker"
# run = "lazydocker"
#
# [[commands]]
# name = "Watch tests"
# run = "bacon test"
# placement = "split"          # "tab" (default) or "split"
```

</details>

## Good to Know

<details>
<summary><strong>Editor, search, worktrees, branches, notifications, preview and more</strong> (13 notes)</summary>

- **Editor (nano by default, optional Helix):** By default, sidetty uses `editor`, `$VISUAL`, `$EDITOR`, then a Helix already downloaded by sidetty (or in `PATH` alongside it), then `nano` (pre-installed on almost every Linux system), then Helix (`hx`/`helix`). When launching plain `nano` without a user `~/.nanorc`, sidetty passes `-l -m -i` (line numbers, mouse, auto-indent) while keeping `/etc/nanorc` syntax highlighting active, adds `-F` (`--multibuffer`) when `editor_reuse = true` so subsequent files open in the same `nano` pane (a `nano` running without `-F` is never reused, since its `Ctrl+R` would insert the file into the current one), and shows a short reminder of essential shortcuts when opening an editor (`nano`, `hx`, `vim`/`nvim`, `micro`, `emacs`, `kak`). Opening a file passes `+line` to nano/Vim/Neovim/Kakoune/micro/Emacs, `file:line:col` to Helix (or your `{file}:{line}:{col}` template), in a fresh shell pane, and reuses the project's running editor when `editor_reuse = true`. While Helix (`hx`/`helix`) is in the foreground, `Alt+Shift+U` and `Alt+Shift+C` are passed through to it (use the palette, `Ctrl+click`, or `c` in the Git panel instead). If you choose Helix in the setup assistant (or the palette's `Editor: install Helix…`), or when no editor is found at all, sidetty downloads the official Helix release (about 17 MB, checksum verified) into `~/.local/share/sidetty/helix`, without `sudo`, then opens the file; a window shows the progress (`Hide` keeps it downloading in the background, `Cancel` stops it). This Helix uses a theme that follows your sidetty theme, light or dark, with the same colours as the preview ([`themes/helix.toml`](themes/helix.toml)); create `~/.config/helix/config.toml` to use your own Helix settings instead. With `helix_download = false`, a terminal opens with your distribution's install command already typed instead. A Helix in your `PATH`, `$VISUAL`, `$EDITOR` or `editor` always comes first.
- **Project search (`rg`):** Project-wide search (`Alt+Shift+M`) uses [`ripgrep`](https://github.com/BurntSushi/ripgrep) (`rg`) if it is in your `PATH`, and falls back to `git grep` inside Git repositories. Outside a Git repository, install `rg` to search file contents.
- **Worktrees:** A worktree is a second copy of the project on another branch, to work (or run an agent) without touching your current files. Each Git worktree opens as a sidetty project, indented with `⎇` under its main repository when open. Create, open, or remove a worktree with a right-click on the project, from the palette (`Project: new / open / remove the worktree…`) or with `Ctrl+W` in the branches window (`Enter` on a branch checked out elsewhere opens its worktree). The default folder follows `<repo>.<branch>`, removal runs `git worktree remove` without `--force` and keeps the branch. Worktrees created outside sidetty (by an agent or on the command line) show up under their repository on their own, and the ones that disappeared are dropped; from two worktrees on, they fold under a `worktrees (n)` row (click, `Enter`, `→`/`←`). A worktree removed from the list by hand stays hidden until you open it again.
- **Branches:** From two local branches on, a repository also lists them under a `branches (n)` row (most recent first; click, `Enter`, `→`/`←`): `✓` marks the branch of the repository folder, `⎇` a branch open in a worktree. Clicking a branch, or `Enter`, never switches the folder: it opens the repository for its own branch, the worktree that has the branch, or otherwise a new worktree (`<repo>.<branch>`, the creation window filled in). Its right-click menu (from the keyboard: `Shift+F10` in the desktop app, `Space` or `F10` in the terminal flavour) can also switch the repository folder to the branch. If a program runs in one of the repository's terminals (an agent, an editor, a command), including those of a project open in one of its subfolders, or the Agents panel has an agent at work there, sidetty asks first and offers a worktree instead: switching would replace the files under it, and its next commits would land on the other branch. The branch list of the Git card asks the same question, also before creating a branch. Branch names reach git after `--`, so a branch named like an option (`--orphan`, which `git update-ref` allows) is never read as one; pushes and merges name the full branch (`refs/heads/…`), so a branch named like a tag, or starting with `+`, is never taken for the tag or for a forced push. Control or right-to-left characters in a name are shown as `�`, in the lists and in the confirmation windows.
- **Markdown tab:** Markdown files are grouped by folder (the project root first). Click a folder, or use `→` and `←`, to open or close it; a green dot marks a file changed in the last minutes, even in a closed folder. Hidden folders and files (whose name starts with a dot, such as `.github/` or the skills and agents of AI tools in `.agents/` and `.claude/`) are left out, so they don't bury the project's own documents; open them from the Files tab or the quick open.
- **New versions:** Once a day at most, sidetty asks GitHub for the latest release (one request, outside the interface thread; the result is kept in `~/.config/sidetty/update-check.json`). When a newer version exists, a small box in the bottom-right corner offers `Install`, `What's new` and `Skip this version`; `×` hides it until the next launch, and the same actions stay in the palette (`Update: …`). `Install` opens a terminal tab with the right command already typed, without Enter: the 1-line installer, `npm install -g sidetty` or `cargo binstall`/`cargo install` for `sidetty-tui` depending on how it was installed; for the desktop app, its installer (`install-gtk.sh`) when it comes from a release, `git pull` then `gtk/install.sh` when it runs from a clone. Nix and local builds only get the release notes. Set `check_updates = false` to turn the check off.
- **sidetty inside sidetty:** Running `sidetty-tui` from a sidetty terminal on a desktop no longer opens a new window without asking. The running sidetty asks whether to run it in that terminal or in a new window, with a `Remember this choice` box; the choice is saved as `nested_launch` in `config.toml`, and the palette command `Settings: sidetty inside sidetty, ask every time` forgets it. `--window` and `--tty` skip the question, and without a desktop it runs in the terminal as before. The desktop app can only open in a window, so it never asks.
- **Notifications:** By default, only the active project sends alerts. When the window is in the background, sidetty tells you when a command lasting at least 10 seconds finishes or a terminal rings its bell. Repeated bells are grouped for 10 seconds. Click to open the project on desktops that support notification actions. When the window has focus, alerts stay inside sidetty. Badges stay visible even with `notifications = "off"`. A pause in terminal output never triggers an alert. The terminal flavour uses `notify-send` on a local desktop and the terminal bell over SSH.
- **Agents & docs:** Full agent launcher and file protocol specification in [docs/agents.md](docs/agents.md) ([français](docs/agents.fr.md)).
- **Preview:** Read-only CommonMark/GFM (tables, whose cells wrap to fit the width, task lists, strikethrough, YAML front matter) and syntax-coloured code (bat's engine in the terminal flavour, Pygments in the desktop app, colours from your theme; `syntax_highlight = false` turns it off). The `✎ editor (e)` button opens the file in your editor, in place of the preview: quit the editor and the preview comes back, reloaded. Files over 2 MiB and binary files are skipped.
- **Native borderless window (`sidetty-tui`):** On a local Linux desktop (Wayland or X11, outside SSH), `sidetty-tui` opens by default in its own native titlebar-free window rendering the `ratatui` grid directly (pixel-exact procedural Box Drawing, Block Elements and Braille, system monospace or `font` from `config.toml`, native Wayland clipboard). When launched from a standalone interactive shell, it detaches (`setsid`) and closes that shell as soon as the window is ready (never closing `tmux`, an IDE terminal, SSH, Sidetty itself, or a shell with other jobs; pass `--keep-terminal` to leave it open, `--tty` to stay inside the current terminal, or build with `--no-default-features` for a pure terminal-only binary).
- **Host terminal tips (`--tty`):** Some terminals intercept `Shift+PgUp/PgDn` (use mouse wheel or `Alt+Shift+S` search); `Shift+Enter` inside TUI panes requires kitty keyboard protocol support (otherwise use `Alt+Enter`). In native window mode, disambiguated keys are always enabled. In the terminal flavour, programs that turn on the kitty keyboard protocol inside a pane (Helix, for example) get it, so `Esc`, `Shift+Enter` and `Ctrl`/`Alt` keys reach them without ambiguity; keys the host terminal can only send the old way (`Ctrl+\`, `Ctrl+]`, `Ctrl+^`, `Ctrl+_`) are passed on unchanged.
- **Git credentials:** Push and pull reuse your existing SSH agent or git credential helper — sidetty never prompts for passwords.

</details>

## Contributing

Contributions are welcome - including macOS/Windows ports for the TUI, new translations, and distro packaging. Please read [CONTRIBUTING.md](CONTRIBUTING.md) before submitting a Pull Request.

<details>
<summary><strong>Repository layout</strong></summary>

```text
gtk/            desktop app (Python, GTK 4, libadwaita, VTE)
tui/            Rust flavour (native borderless window + terminal TUI: ratatui, alacritty_terminal, winit)
npm/            npm/npx wrapper & platform binary packaging scripts
themes/         colour themes shared by both
i18n/           translations shared by both
tests/          shared parity test fixtures (agents, Markdown, config.toml, links, editor, fuzzy, search, worktrees, branches, project menu)
docs/           build guides, agents protocol, screenshots, logo
install.sh      1-line installer for sidetty-tui (x86_64 & aarch64)
install-gtk.sh  1-line installer for the desktop app
flake.nix       Nix Flake for sidetty-tui
```

</details>

## Acknowledgements

sidetty stands on the shoulders of these projects. Thank you to their authors.

| Project | Used for | License |
| :--- | :--- | :--- |
| [Helix](https://helix-editor.com) | Optional modal editor, downloaded on demand (official release) | MPL-2.0 |
| [bat](https://github.com/sharkdp/bat), through [syntect](https://github.com/trishume/syntect) and [two-face](https://github.com/CosmicHorrorDev/two-face) | Syntax colouring of the preview (terminal flavour): bat's engine, languages and `ansi` theme ([licenses of the language definitions](https://github.com/CosmicHorrorDev/two-face/blob/main/generated/acknowledgements_full.md)) | MIT / Apache-2.0 |
| [Pygments](https://pygments.org) | Syntax colouring of the preview (desktop app) | BSD-2-Clause |
| [ripgrep](https://github.com/BurntSushi/ripgrep) | Project search, when installed | Unlicense / MIT |
| [ratatui](https://ratatui.rs) and [alacritty_terminal](https://github.com/alacritty/alacritty) | Interface and terminals of `sidetty-tui` | MIT / Apache-2.0 |
| [winit](https://github.com/rust-windowing/winit), [softbuffer](https://github.com/rust-windowing/softbuffer), [cosmic-text](https://github.com/pop-os/cosmic-text) and [smithay-clipboard](https://github.com/Smithay/smithay-clipboard) | Native borderless window, text rendering and Wayland clipboard for `sidetty-tui` | MIT / Apache-2.0 |
| [GTK](https://gtk.org), [libadwaita](https://gnome.pages.gitlab.gnome.org/libadwaita/) and [VTE](https://gitlab.gnome.org/GNOME/vte) | Interface and terminals of the desktop app | LGPL |
| [pulldown-cmark](https://github.com/pulldown-cmark/pulldown-cmark) | Markdown preview | MIT |

## License

Distributed under the MIT License. See [LICENSE](LICENSE) for details.
