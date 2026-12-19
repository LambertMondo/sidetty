**sidetty v0.7.0** — *The terminal in the middle. Git on the side.*

Notifications now speak only when it matters: by default for the project you work on, when a long command ends or a terminal rings, never for a pause in the output. The Projects panel can be resized, and Git actions are safer with unusual file names, folders, drafts and results that arrive late.

---

## What's new

### Both flavours
- **Notifications that matter:** by default, only the active project sends alerts; `notifications = "all"` in `config.toml` includes every project, and `"off"` none (the badges of the project list stay). An alert comes when a command of 10 seconds or more ends or a terminal rings its bell, never for a pause in the output, and bells close together are grouped for 10 seconds. While the window has focus, alerts stay inside sidetty as toasts. Otherwise a desktop notification names the project, with its parent folder when two open projects share a name, and a click opens it on desktops that support it. Over SSH, the terminal flavour rings the terminal bell instead.
- **Resizable Projects panel:** drag its bottom edge, or press `Alt+Shift+J` / `Alt+Shift+K`. The height is saved, and the palette command `View: auto-size Projects panel` goes back to a height that follows the list. The cards below keep room for their headers.

## Fixed
- **Desktop notifications (desktop app):** they were never shown, because a wrong method name made sending them fail. They now appear with the sidetty icon.
- **File names with `*`, `?` or `[`:** staging, unstaging, discarding or diffing such a file read its name as a pattern, so acting on `*.txt` also acted on every other `.txt` file, and discarding it could throw away their changes. File names now reach git literally.
- **Discard and folders:** when a file had become a folder since the last refresh, discarding it could delete the whole folder. The whole selection is now checked first: sidetty refuses and changes nothing.
- **Pull and sync:** they now wait for the other Git writes of the project (commit, staging, worktree creation…). Fetch and push still run alongside.
- **Commit drafts:** a generated commit message, or a commit that finished late, could overwrite a draft written in the meantime. The draft is now kept; for a generated message, sidetty says `Draft changed. Generated message ignored.`
- **Late results:** Git results for a project removed, or removed and reopened, in the meantime are dropped instead of landing on it. A worktree created in the background no longer takes the screen when you have moved to another project.
- **Worktree removal refused by git:** the worktree's terminals were closed before git answered, and lost when git refused (uncommitted changes, for example). They now stay open until the worktree is removed.
- **Removing a background project (terminal flavour):** removing a project other than the active one reset the active project's open tab, selection and scroll; they now stay as they were.
- **Pending confirmations (terminal flavour):** clicking a notification for another project while a confirmation was open (discard, branch switch…) could apply it to the newly opened repository. It is now cancelled, and an open commit message is kept as a draft.
- **Secondary text (terminal flavour):** captions, folder names and hints drawn in the palette's dark gray were hard to read with some themes. They now use a gray mixed from the theme's text and background colours, while programs in the terminals keep their own ANSI gray. The title of the focused card takes the accent colour.
- **Large outputs:** diff and commit previews read only what they can show instead of loading the whole output. Agent logs are read in chunks of at most 2 MiB, and a longer line shows `… (log line too large)`; the log on disk stays intact.
- **Long change lists (terminal flavour):** the Changes tab draws only the visible rows, so a repository with tens of thousands of changed files stays responsive.

## Under the hood
- **Dependencies:** Serde and pin-project-lite updated to replace yanked versions.
- **Fewer redraws (terminal flavour):** while terminals write, the activity indicators refresh at most every 120 ms.
- **Timers (desktop app):** the Git and agent timers stop when the window closes, or when the Agents panel is turned off.

---

## Install / Upgrade (Linux)

From v0.6.0 on, sidetty tells you about this version in a small box in the bottom-right corner: `Install` opens a terminal tab with the right command already typed. You can also update by hand with the commands below.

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

Or download `sidetty-tui-v0.7.0-<arch>-linux.tar.gz` (and `.sha256`) from the assets below:

```sh
sha256sum -c sidetty-tui-v0.7.0-x86_64-linux.tar.gz.sha256
tar xzf sidetty-tui-v0.7.0-x86_64-linux.tar.gz
install -Dm755 sidetty-tui ~/.local/bin/sidetty-tui
sidetty-tui --version
```

### Desktop app — `sidetty` (Python, GTK 4, libadwaita, VTE; any architecture)

```sh
# Dependencies on Ubuntu 24.04+ / Debian 13+ (Fedora & Arch: docs/build-gtk.md)
sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91 python3-pygments

# 1-line installer (downloads only sidetty-gtk-v0.7.0.tar.gz, SHA-256 verified)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh
```

Already running the desktop app from a clone? `git pull` in the clone still updates it, or run the installer above: it takes over the `sidetty` command. To install the archive from the assets below yourself: `sh install-gtk.sh --archive sidetty-gtk-v0.7.0.tar.gz` (checked against the `.sha256` file next to it). To uninstall: `curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh -s -- --uninstall`.

---

**Full Changelog:** https://github.com/LambertMondo/sidetty/compare/v0.6.0...v0.7.0
