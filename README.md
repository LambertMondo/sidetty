<p align="center">
  <img src="docs/logo-banner.png" alt="sidetty" width="547">
</p>

<p align="center"><b>The terminal in the middle. Git on the side.</b></p>

<p align="center">
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-8b5cf6"></a>
  <img alt="Platform: Linux" src="https://img.shields.io/badge/platform-Linux-f97316">
  <a href="README.fr.md"><img alt="Français" src="https://img.shields.io/badge/lire_en-français-555"></a>
</p>

---

**sidetty** (*side* + *tty*) is a lightweight workspace for people who live in the
terminal: real terminals on the right, your projects and their **git tree** on the
left, the way the source-control panel of VS Code or Cursor shows it, without
loading an IDE.

It comes in two flavours with the same features:

| | **sidetty** (desktop app) | **sidetty-tui** (100% terminal) |
|---|---|---|
| Runs | in its own window | inside the terminal you already use |
| Built with | Python, GTK 4, libadwaita, VTE | Rust, ratatui, alacritty_terminal |
| Memory | ~145 MB | **~10 MB** |
| Platform | Linux | Linux |

![sidetty, desktop app](docs/screenshots/gui-dark.png)

![sidetty-tui, inside a terminal](docs/screenshots/tui-overview.png)

## Philosophy

- **The terminal is where the work happens.** Coding agents such as Claude Code or
  Codex, test runners, servers: everything runs in a shell. The terminal should be
  the centre of the screen, not a strip at the bottom of an editor.
- **You still need to see what changes.** Which files moved, what the diff looks
  like, which branch you are on, what was merged: a git panel answers that at a
  glance and lets you commit without leaving the keyboard.
- **Nothing else.** No editor, no indexing, no extensions, no telemetry. Opening an
  IDE only to get "a terminal and the git tree" can cost gigabytes of RAM; sidetty
  costs about 10 MB in the terminal flavour.
- **Your tools, your terminal.** sidetty uses your shell, your prompt and, in the
  terminal flavour, your terminal's colours and fonts. It does not replace your
  editor.

## Features

**Terminals**
- Tabs, and splits to the right or below as many times as you like, in equal
  parts. Drag a separator to resize.
- Full-screen a pane and come back (Alt+Shift+Z). Move between panes with
  Alt+Shift+arrows.
- Every tab tells you what is going on: **○ folder** when the shell is idle,
  **● program** while something runs (with the title it sets, e.g. Claude Code),
  and a spinner while it is producing output. Close a tab with its **×**.
- Programs that use the mouse (Claude Code, vim, htop…) receive it. Elsewhere,
  drag to select and copy.
- **Ctrl+click** opens links (URLs and OSC 8 hyperlinks), **double-click** and
  **triple-click** select a word or a line, **Shift+click** extends the
  selection, **right-click** opens a menu (copy, paste, select all, open or copy
  link, split, close), and **middle-click** pastes the latest selection — in
  both flavours.
- Scroll the history with **Shift+PgUp/PgDn** and **Shift+Home/End**; when
  scrolled up, a clickable **↑ n lines** badge jumps back to the bottom. Search
  the history with **Alt+Shift+S** (smart case, **Enter**/**↑** and **↓** to
  step through matches, **Esc** to close).
- **Long-command notifications**: when a command that ran for at least 10 s
  finishes out of view (another tab, another project, hidden behind a zoomed
  pane, or unfocused window), sidetty marks the tab with **✓**, shows a message
  with its duration, and triggers a bell (terminal flavour) or desktop
  notification (desktop app) if the window is not focused.
- **Shift+Enter** inserts a new line without submitting (e.g. in Claude Code)
  whenever a program is running in the foreground; at the shell prompt it
  behaves like a normal Enter. In the terminal flavour this requires a host
  terminal supporting the kitty keyboard protocol (kitty, foot, WezTerm,
  Ghostty, Alacritty…); otherwise use **Alt+Enter**.
- Rename any terminal tab (double-click on the tab or command palette), reorder
  tabs (drag on the tab bar or command palette), and move or resize panes from
  the keyboard (command palette, then arrow keys).
- Tabs, splits, custom tab names and working directories are restored per
  project on restart, with `claude --continue` pre-filled where Claude Code was
  running (without pressing Enter). Set `restore_session = false` in
  `config.toml` to disable it.

**Projects**
- A list of folders at the top of the sidebar. Each project keeps its own
  terminals, which keep running when you switch to another project.
- Per project: current branch, number of changed files, an `⚙ N` badge when an
  inactive project has active AI agents, and an activity dot. Blue and pulsing:
  a terminal is writing (your agent is working). Green: new output you have not
  seen. Orange: a terminal rang its bell.

**Agents**
- A live **Agents** panel appears between Projects and Git whenever AI agents
  are working on the active project, and stays visible for 30 s after the last
  one finishes.
- **Claude Code sub-agents** are detected automatically with zero setup. Any
  other background CLI (`agy`, `codex exec`, `claude -p`…) can register via the
  built-in launcher (`$SIDETTY_AGENT_CMD --name "…" -- <command>`) or the
  file-based protocol.
- Click an agent to watch it work like a conversation in a `◆ <name>` tab: its
  prompt (collapsed, **e** to expand), its thinking, each tool call on one line
  with task lists and trimmed results (**c** toggles compact mode to hide tool
  results, **n** / **N** jump between prompts, responses and errors), and its
  answers rendered as Markdown. A running generic agent can be stopped from its
  tab (**x** or stop button) or the command palette (with confirmation). The log
  format is detected automatically (Claude Code sub-agents, `claude -p` and
  `agy` in stream-json mode, plain text). Use **Alt+Shift+A** to jump to the
  panel (or open the project's agent history when idle), and the command palette
  to copy or install the AI instructions snippet.
- Full specification: [docs/agents.md](docs/agents.md).

**Git** (the source-control panel)
- Current branch and branch picker: search, create, switch to remote branches,
  "merged" badge, merge, delete.
- Sync with ↓↑ counters: pull then push, "Publish" for a new branch, plus fetch,
  pull and push separately.
- Commit message and **Commit** button. When nothing is staged, all changes are
  included. Also "Commit and push" and "Amend the last commit".
- Optional: let **Claude Code** draft the commit message (`claude -p`, Haiku model,
  following the style of your recent commits). Any other command can be
  configured.
- Changes grouped as staged, unstaged and conflicts. Stage, unstage or discard
  each file or all of them at once.
- Click a file to open its **diff** in a tab, with line numbers.
- **Commit graph** with lanes, merges, branch and tag badges, for all branches or
  the current one only. Click a commit to see it.
- Merge or rebase in progress: continue or abort from the panel. Stash and stash
  pop.
- Refreshes on its own: watches `.git`, terminal activity and a light poll. Git
  never runs on the UI thread, so the interface never freezes.

**Files & Markdown preview**
- Three tabs on the Git card: **Changes**, **Files** (lazy-loaded project tree
  with git-ignored files dimmed and git status badges) and **Markdown** (flat
  list of the project's Markdown documents, most recently modified first, with a
  green dot for files edited in the last 5 minutes — handy to follow files
  written by agents).
- Clicking (or pressing Enter on) a file opens a **preview column** to the right
  of the terminals (rendered CommonMark/GFM Markdown or plain text) that reloads
  automatically whenever the file changes on disk while preserving your scroll
  position, and keeps following the end when you are already there: you can
  watch an agent write its plan or report live. A deleted file is marked
  "(deleted)" and its last content stays on screen.
- Each project remembers its open file. Resize the column with the mouse (its
  width is remembered); in a narrow terminal it takes the whole main area.
  **Alt+Shift+F** jumps to the file tree, **Alt+Shift+→ / ←** moves between the
  terminals and the preview, **Esc** or **q** closes it.

**Everywhere**
- **First-run setup assistant**: on first launch, a short 4-step assistant (in
  English by default) lets you pick the interface language, try terminal colour
  themes with a live preview, configure the **Agents** panel and its tool
  instructions, and review the essential shortcuts. Relaunch it at any time
  from the command palette (**Settings: setup assistant…**) or, in the desktop
  app, from the main menu.
- **Command palette** (Ctrl+Space): every action, searchable, with its shortcut.
- **Slim rail & collapsible cards**: collapse the sidebar into a slim rail
  (**Alt+Shift+B**, or `«` in the terminal flavour) that keeps project initials,
  activity dots, active agents and the git change count, and collapse any
  sidebar card (Projects, Agents, Git, Graph) down to its title line by clicking
  its header or pressing **-** (in the terminal flavour).
- **Same shortcuts in both flavours**: Alt+Shift+letter.
- **Themes**, shared by both flavours: Adwaita dark and light, Catppuccin Mocha,
  Dracula, Gruvbox, Nord, Solarized dark and light, Tokyo Night, or your system or
  terminal colours.
- The sidetty logo fills empty spaces: a new terminal, an empty graph, a clean
  working tree.

| | |
|---|---|
| ![Diff and light theme](docs/screenshots/gui-light-diff.png) | ![Command palette](docs/screenshots/gui-palette.png) |
| ![Diff in the terminal flavour](docs/screenshots/tui-diff.png) | ![Catppuccin theme](docs/screenshots/tui-theme.png) |

## Install

sidetty runs on **Linux**. The guides cover Ubuntu/Debian, Fedora and Arch:

- **Desktop app**: [docs/build-gtk.md](docs/build-gtk.md). On Ubuntu 24.04+ / Debian 13+:

  ```sh
  sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91
  git clone https://github.com/LambertMondo/sidetty.git
  cd sidetty/gtk && ./install.sh      # then: sidetty [folder…]
  ```

- **Terminal flavour**: [docs/build-tui.md](docs/build-tui.md). Download the
  binary from the [releases](https://github.com/LambertMondo/sidetty/releases), or
  build it with Rust 1.85+:

  ```sh
  cd sidetty/tui && cargo build --release
  install -Dm755 target/release/sidetty-tui ~/.local/bin/sidetty-tui
  ```

## Usage

```sh
sidetty                 # desktop app: reopens your projects
sidetty .               # adds (or reopens) the current folder
sidetty-tui             # terminal flavour: the current folder becomes the active project
sidetty-tui ~/a ~/b     # several projects at once
sidetty agent --name "Review" -- <cmd>       # wrap a background agent (or sidetty-tui agent)
```

### Shortcuts (both flavours)

| Action | Keys |
|---|---|
| Command palette | **Ctrl+Space** |
| Split right / below | **Alt+Shift+D** / **Alt+Shift+E** |
| New tab / close pane | Alt+Shift+T / Alt+Shift+W |
| Full-screen pane (toggle) | Alt+Shift+Z |
| Neighbouring pane | Alt+Shift+← ↑ ↓ → |
| Next / previous tab | Alt+Shift+N / Alt+Shift+P |
| Search the terminal history | Alt+Shift+S |
| Next / previous project | Alt+Shift+PgDn / Alt+Shift+PgUp |
| Add a project | Alt+Shift+O |
| Agents panel (or history) | Alt+Shift+A |
| Git panel / commit message | Alt+Shift+G / Alt+Shift+C |
| Project files (tree) | Alt+Shift+F |
| Sidebar (expand / slim rail) / refresh git | Alt+Shift+B / Alt+Shift+R |
| Help / quit | Alt+Shift+H / Alt+Shift+Q |

The desktop app also accepts Ctrl+Shift+T, W, D, E, Z, O, B, G and R. In the
terminal flavour, Ctrl+Shift belongs to your terminal (new tab, copy, paste…), so
sidetty sticks to Alt+Shift, which terminals leave free. Ctrl+letter combinations
always go to your programs (Ctrl+B, Ctrl+R… for Claude Code, readline or tmux).

In the git panel (Alt+Shift+G, Esc to go back to the terminal):

| Key | Action |
|---|---|
| Tab · ↑ ↓ · Enter | next section · move · open (project, diff, file, commit) |
| - | collapse or expand the focused card |
| t · T · ← → | switch tab (Changes / Files / Markdown) · collapse / expand folder |
| Space (or s) · u | stage or unstage · unstage |
| x · X | discard the file's changes · all changes (with confirmation) |
| a · A | stage all · unstage all |
| c · m · g | commit message · amend · let Claude draft the message |
| p · P · f · y | push · pull · fetch · sync |
| b · z · Z | branches · stash · stash pop |

In the preview column (Alt+Shift+→ from the rightmost terminal, or a click):

| Key | Action |
|---|---|
| ↑ ↓ · j k | scroll by one line |
| PgUp · PgDn · Space | scroll by one page |
| Home · End · g G | top · bottom (the end is then followed as the file grows) |
| Esc · q | close the preview |
| Alt+Shift+← | back to the terminal |

## Configuration

Optional `~/.config/sidetty/config.toml` (shared by both flavours; `font` and
`theme` apply to the desktop app only, while `scrollback`, `shell`, `language`,
`poll_interval`, `commit_message_command`, `agents`, `agents_retention_days` and
`restore_session` apply to both):

```toml
font = "JetBrains Mono 12"     # desktop app only; default: your system monospace font
scrollback = 10000             # both flavours
shell = "/usr/bin/zsh"         # both flavours; default: your login shell
theme = "system"               # desktop app only: "system", "dark" or "light"
language = "auto"              # both flavours: "auto" (system), "fr" or "en"
poll_interval = 3              # both flavours; seconds between two git polls while focused (min: 1)
agents = true                  # both flavours; false disables the Agents panel, scanning and env vars
agents_retention_days = 7      # both flavours; days to keep finished generic agent logs (min: 1)
restore_session = true         # both flavours; restore terminal tabs, splits and folders on restart
# Both flavours: command (string or list of strings) that receives instructions + diff on stdin
# and prints a commit message:
# commit_message_command = "codex exec -"
# commit_message_command = ["codex", "exec", "-"]
```

The chosen theme, the projects and the panel sizes are remembered.

Environment variables:

- `SIDETTY_NO_SETUP`: set to any non-empty value (e.g. `SIDETTY_NO_SETUP=1`) to
  skip the first-run setup assistant (useful in scripts, automated tests or
  demos).

## Good to know

- **Language**: the interface is available in **English** and **French**. You
  can pick your language in the setup assistant (palette → **Settings: setup
  assistant…**) or set `language = "en"`, `"fr"` or `"auto"` (system language)
  in `~/.config/sidetty/config.toml`. Other translations are welcome.
- **Linux only.** macOS and Windows ports are welcome contributions: the terminal
  flavour relies on crates that already support both, see
  [CONTRIBUTING.md](CONTRIBUTING.md).
- The preview is **read-only**: sidetty is still not an editor. Markdown follows
  CommonMark with GitHub tables, task lists and strikethrough, plus YAML front
  matter on the first line. Images show their alt text and address, links are
  not clickable. Files over 2 MiB and binary files are not previewed.
- Push and pull use the credentials you already have (ssh agent, git credential
  helper). sidetty never asks for a password.
- The terminal flavour does not display images inside panes (sixel or kitty
  graphics). Pasting an image into Claude Code or Codex works, because those tools
  read the clipboard themselves.

## Repository layout

```
gtk/      desktop app (Python, GTK 4, libadwaita, VTE)
tui/      terminal flavour (Rust, ratatui, alacritty_terminal)
themes/   colour themes shared by both
i18n/     translations shared by both
tests/    test data shared by both (agent logs and conversations, Markdown documents, config.toml edits)
docs/     build guides, agents protocol, screenshots, logo
```

## License

[MIT](LICENSE)
