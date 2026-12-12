**sidetty v0.6.0** — *The terminal in the middle. Git on the side.*

Each flavour now has its own download. The desktop app gets a 1-line installer that fetches only its own archive (about 220 KB), next to the `sidetty-tui` binaries, so you install only the flavour you use. This release also brings each repository's branches in the project list, update notices, desktop notifications, worktrees that show up on their own, Markdown tables that wrap, and a source tree grouped by subject.

---

## What's new

### Both flavours
- **Separate downloads per flavour:** the release assets now hold `sidetty-tui-v0.6.0-<arch>-linux.tar.gz` for the terminal flavour and `sidetty-gtk-v0.6.0.tar.gz` for the desktop app. `install-gtk.sh` checks the system dependencies, downloads only the desktop archive, verifies its SHA-256 checksum, and adds the `sidetty` command, the applications menu entry and the icon. A clone is no longer needed to install the desktop app (it remains the way to contribute).
- **New versions:** once a day at most, sidetty asks GitHub for the latest release, outside the interface thread. When a newer one exists, a small box in the bottom-right corner offers `Install`, `What's new` and `Skip this version` (also in the palette, `Update: …`). `Install` opens a terminal tab with the command that matches how sidetty was installed, typed but not run: `install.sh`, npm or Cargo for `sidetty-tui`; `install-gtk.sh`, or `git pull` for a clone, for the desktop app. `check_updates = false` turns it off.
- **Notifications:** when the terminals of a project have been writing for 10 seconds or more, then fall silent while you look elsewhere (typically an agent that finished or waits for an answer), sidetty sends a desktop notification; click it to open the project. Output you watched as it came does not count, and a project keeps at most one notification, which goes away when you open the project. The end of a long command is announced the same way when the window is not focused.
- **Branches under each repository:** from two local branches on, a repository lists them under a `branches (n)` row, `✓` for the branch of its folder and `⎇` for a branch open in a worktree. Clicking a branch never switches the folder: it opens the worktree that has the branch, or a new worktree (`<repo>.<branch>`, the creation window filled in). Switching the repository folder itself stays in the right-click menu; when a program or an agent works in that folder, sidetty asks first and offers a worktree instead, since the files would change under it and its next commits would land on the other branch. Programs in a project open in a subfolder of the repository count too. The branch list of the Git card asks the same question, also before creating a branch.
- **Worktrees created outside sidetty:** a repository now lists its linked worktrees, also those created by an agent or on the command line, and drops the ones that disappeared. From two worktrees on, they fold under a `worktrees (n)` row (click, `Enter`, `→`/`←`). A worktree removed from the list by hand stays hidden until you open it again.
- **sidetty inside sidetty:** running `sidetty-tui` from a sidetty terminal on a desktop asks the running sidetty whether to run it in that terminal or in a new window, with a `Remember this choice` box (`nested_launch` in `config.toml`; the palette command `Settings: sidetty inside sidetty, ask every time` forgets it). `--window` and `--tty` skip the question.
- **Markdown tables wrap:** a table wider than the view shrinks its widest columns first, then the text of each cell wraps inside its column, so nothing is cut with `…` any more. The desktop app recuts tables when the preview or an agent tab is resized.
- **Markdown tab without hidden folders:** hidden folders and files, whose name starts with a dot (`.github/`, the skills and agents of AI tools in `.agents/` or `.claude/`…), are left out, so they no longer bury the project's own documents. They stay available from the Files tab and the quick open.

### Terminal flavour (`sidetty-tui`)
- **Window buttons and menu:** the borderless window's tab bar gets minimize `─` and maximize `□` buttons (`Alt+Shift+D` / `Alt+Shift+E` still split). A right-click on empty space opens the desktop's window menu on Wayland, or a small menu (minimize, maximize, full screen) on X11.

## Fixed
- **Branch names read as options:** a local branch named like an option (`--orphan=x`, which `git update-ref` accepts) made `git switch` create an orphan branch, and `git worktree add` read it the same way. Branch names now reach git after `--` (switch, delete, merge, push, worktree add and remove), and control or right-to-left characters in a branch name are shown as `�`.
- **Branches named like a tag or starting with `+`:** merging a branch that shares its name with a tag merged the tag, and pushing a branch named `+wip` without upstream force-pushed `wip` instead. Pushes and merges now name the full branch (`refs/heads/…`). The branch list of the Git card also showed such a branch as `heads/v1.0`, which could be neither switched to nor deleted.
- **Branch names in confirmations:** the merge, delete and worktree removal windows showed a branch name with right-to-left characters as is, so it could read differently from the list; they now show `�` like the list.
- **Setup assistant text (terminal flavour):** descriptions, the step number and `Skip` were drawn in the palette's dark gray, hard to read on a dark background and invisible with solarized-dark; they now use the normal text color. The `Back` button stays readable with light themes.
- **New worktree for an existing branch:** confirming the window before the branch list had loaded tried to create the branch and failed; the existing branch is now opened.
- **npm:** `npm install -g sidetty` also installed a `sidetty` command that ran the terminal flavour, which could shadow the desktop app depending on `PATH` order. The package now installs only `sidetty-tui`; `npx sidetty` is unchanged.
- **Collapsed sidebar:** a repository with many worktrees showed one row per worktree in the collapsed sidebar; it now shows one row per repository.
- **Mouse wheel (terminal flavour):** in the Changes, Files and Markdown tabs of the Git card, one wheel notch moved the selection three lines and skipped entries; it now moves one line.
- **Taskbar icon (terminal flavour):** the `sidetty-tui` window had no icon on GNOME, because the X11 name overwrote the Wayland app_id. It now has its own app_id, installs a hidden menu entry and the sidetty icon in `~/.local/share` when it opens, and carries the icon itself for X11 desktops; `install.sh --uninstall` removes them.
- **Wide symbols (terminal flavour window):** symbols missing from the monospace font (`●`, `❯`, `⏺`…) came from a wider fallback font and were cut at the cell edge; they are now scaled down and centred.
- **Commit graph:** it took the width of the widest part of the loaded history, which left a large gap before the messages once old parallel branches had scrolled out of view; it now fits the lanes on screen.

## Under the hood
- **Source tree grouped by subject**, the same in both flavours: `launch/`, `config/`, `git/`, `agents/`, `files/`, `text/`, `terminal/` and `ui/` (plus `window/` for the terminal flavour, and `sidebar/`, `tabs/`, `dialogs/` inside the desktop app's `ui/`). See the *Code layout* section of `CONTRIBUTING.md`.
- **Release workflow:** builds the desktop archive (reproducible, refused if the tag is not the app's version) next to the `sidetty-tui` binaries; the CI builds it on every push.

---

## Install / Upgrade (Linux)

v0.5.0 has no update notice yet: update by hand this time, with the commands below. From v0.6.0 on, sidetty tells you when a new version is out.

### Terminal flavour — `sidetty-tui` (Rust; `x86_64` & `aarch64`)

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

Or download `sidetty-tui-v0.6.0-<arch>-linux.tar.gz` (and `.sha256`) from the assets below:

```sh
sha256sum -c sidetty-tui-v0.6.0-x86_64-linux.tar.gz.sha256
tar xzf sidetty-tui-v0.6.0-x86_64-linux.tar.gz
install -Dm755 sidetty-tui ~/.local/bin/sidetty-tui
sidetty-tui --version
```

### Desktop app — `sidetty` (Python, GTK 4, libadwaita, VTE; any architecture)

```sh
# Dependencies on Ubuntu 24.04+ / Debian 13+ (Fedora & Arch: docs/build-gtk.md)
sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91 python3-pygments

# 1-line installer (downloads only sidetty-gtk-v0.6.0.tar.gz, SHA-256 verified)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh
```

Already running the desktop app from a clone? `git pull` in the clone still updates it, or run the installer above: it takes over the `sidetty` command. To install the archive from the assets below yourself: `sh install-gtk.sh --archive sidetty-gtk-v0.6.0.tar.gz` (checked against the `.sha256` file next to it). To uninstall: `curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh -s -- --uninstall`.

---

**Full Changelog:** https://github.com/LambertMondo/sidetty/compare/v0.5.0...v0.6.0
