**sidetty v0.2.0** — *The terminal in the middle. Git on the side.*

A major release bringing full feature parity across both flavours — **sidetty** (GTK 4 desktop app) and **sidetty-tui** (100% terminal, ~10 MB RAM) — with AI agent tracking, live Markdown preview, clickable terminal output, session restore, a slim sidebar, and a guided setup assistant.

---

## Highlights & Everything sidetty Can Do Today

### Agents Panel & Live Conversation View
- **Zero-setup Claude Code tracking:** Claude Code sub-agents working on the active project appear automatically in a live **Agents** panel (and stay visible for 30 s after finishing, with an `⚙ N` badge on inactive projects).
- **Generic CLI launcher & protocol:** Wrap any background CLI (`agy`, `codex exec`, `claude -p`…) with `sidetty agent --name "…" -- <cmd>` (or `sidetty-tui agent`), or integrate via the file-based protocol ([docs/agents.md](https://github.com/LambertMondo/sidetty/blob/main/docs/agents.md)).
- **Conversation view (`◆ <name>` tab):** Follow an agent's prompt (`e` to expand), thinking, single-line tool calls with task lists and trimmed results, and Markdown-rendered answers — with automatic log format detection.
- **Navigation & control:** Toggle compact mode (`c`), jump between prompts/responses/errors (`n` / `N`), stop running generic agents (`x`, stop button, or palette), jump to the panel or agent history (`Alt+Shift+A`), and copy/install the AI instructions snippet from the command palette.

### Project File Browser & Live Markdown Preview
- **Three sidebar tabs:** Switch between **Changes**, **Files** (lazy-loaded project tree with git status badges and dimmed git-ignored entries), and **Markdown** (project `.md` files sorted by recent edit, with a green dot for files modified in the last 5 minutes).
- **Live-reloading preview column:** Open any Markdown (CommonMark/GFM tables, task lists, strikethrough, YAML front matter) or plain-text file beside your terminals. It reloads automatically on disk changes while preserving your scroll position — and follows the bottom as an agent writes a plan or report.
- **Keyboard-first:** Jump to the file tree (`Alt+Shift+F`), move between terminals and preview (`Alt+Shift+→` / `Alt+Shift+←`), scroll with `j`/`k`/`g`/`G`, and close with `Esc` or `q`.

### Clickable Links, File Paths & Commits + Keyboard Hints
- **Jump from terminal output to code:** `Ctrl+click` a URL or OSC 8 link to open it, a project file path (such as `src/app.rs:42:5` or a diff `a/…` path) to open it in the preview column at that exact line (or as its diff if modified), or a commit hash to view the commit.
- **Keyboard hints mode (`Alt+Shift+U`):** Labels every visible URL, file path, and commit id on screen — type a label to open it, or hold `Shift` to copy it (`Esc` cancels).
- **Rich selection & mouse support:** Double-click for a word, triple-click for a line, `Shift+click` to extend selection, `Shift+drag` inside mouse-aware programs (`vim`, `claude`, `htop`), middle-click to paste, and a right-click terminal menu.

### Smarter Terminals, Layout & Session Restore
- **Tab activity indicators:** See at a glance when a shell is idle (`○ folder`), running a program (`● program` with live title), or actively outputting (spinner), and close tabs with `×`.
- **Flexible tabs & panes:** Unlimited right/down splits (`Alt+Shift+D` / `E`), zoom (`Alt+Shift+Z`), double-click to rename tabs, drag or use the command palette to reorder tabs, and move or resize panes from the keyboard.
- **Per-project session restore:** Tabs, splits, tab names, and working directories come back automatically on restart, with `claude --continue` pre-filled (not auto-executed) where Claude Code was running (`restore_session = true`).
- **Long-command notifications:** Commands running ≥ 10 s that finish out of view leave a `✓` on their tab, a duration message, and a terminal bell (`sidetty-tui`) or desktop notification (`sidetty`).
- **History scrolling & search:** Scroll with the wheel, `Shift+PgUp/PgDn`, or `Shift+Home/End`, jump back via the clickable `↑ n lines` badge, and search scrollback with `Alt+Shift+S` (smart case).
- **Better typing & terminal integration:** `Shift+Enter` inserts a newline in Claude Code and similar CLIs (via kitty keyboard protocol in TUI, or `Alt+Enter`), plus focus events and cursor shape forwarding.

### Source Control (Git) & Reliability
- **Full Git panel (`Alt+Shift+G`):** Auto-refreshing changes (staged, unstaged, conflicts), inline diffs with line numbers, branch picker (search, create, switch, merge, delete), sync/publish/fetch/pull/push, commit/amend, optional AI-drafted commit messages (`claude -p` or any `commit_message_command`), merge/rebase continue & abort, stash/pop, and a multi-lane commit graph.
- **Rock-solid background operations:** Live `.git` watching, off-UI-thread repository discovery, command timeouts and per-project write locks in `sidetty-tui`, and a clickable Commit button in the TUI.

### First-Run Setup, Sidebar Ergonomics, Themes & i18n
- **Slim rail & collapsible cards:** Collapse the sidebar into a slim rail (`Alt+Shift+B`) showing project initials, activity dots, active agent count, and git change count; collapse any card individually by clicking its title or pressing `-`.
- **4-step first-run setup assistant:** Choose language, preview shared colour themes live, configure the Agents panel and tool instructions, and review shortcuts (relaunchable anytime from the command palette; skip with `SIDETTY_NO_SETUP=1`).
- **English & French + shared config:** Full EN/FR translations, 9 built-in shared themes (plus system/terminal colours), command palette (`Ctrl+Space`), and a single `~/.config/sidetty/config.toml` shared by both flavours (edited in place without stripping comments).

---

## Install / Upgrade (Linux)

### `sidetty-tui` (Terminal flavour — Rust, x86_64 Linux)

Download `sidetty-tui-v0.2.0-x86_64-linux.tar.gz` (and `.sha256`) from the assets below:

```sh
sha256sum -c sidetty-tui-v0.2.0-x86_64-linux.tar.gz.sha256
tar xzf sidetty-tui-v0.2.0-x86_64-linux.tar.gz
install -Dm755 sidetty-tui ~/.local/bin/sidetty-tui
sidetty-tui --version
```

Or build from source (Rust 1.85+): see [docs/build-tui.md](https://github.com/LambertMondo/sidetty/blob/main/docs/build-tui.md) ([français](https://github.com/LambertMondo/sidetty/blob/main/docs/build-tui.fr.md)).

### `sidetty` (Desktop app — Python, GTK 4, libadwaita, VTE)

```sh
# Ubuntu 24.04+ / Debian 13+ (see docs/build-gtk.md for Fedora & Arch)
sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/gtk && ./install.sh
```

If already installed via `./install.sh`, simply run `git pull` in your clone. See [docs/build-gtk.md](https://github.com/LambertMondo/sidetty/blob/main/docs/build-gtk.md) ([français](https://github.com/LambertMondo/sidetty/blob/main/docs/build-gtk.fr.md)).

---

**Full Changelog:** https://github.com/LambertMondo/sidetty/compare/v0.1.0...v0.2.0
