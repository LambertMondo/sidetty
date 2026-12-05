**sidetty v0.3.0** — *The terminal in the middle. Git on the side.*

This release makes sidetty easier for people who do not live in Git: files open in a real editor (Helix, downloaded for you if you have none), diffs read side by side with the changed words highlighted, and the common actions are one click away with their shortcuts shown. As always, both flavours get the same features — **sidetty** (GTK 4 desktop app) and **sidetty-tui** (100% terminal).

---

## Highlights

### Editor, with Helix built in
- **Open files in your editor:** `e` (or the `✎ editor (e)` button of the preview), `Ctrl+click`, quick open and search with `path_links = "editor"` (`Alt+Enter` for the other choice). Helix receives `file:line:col`; Vim/Neovim, Kakoune, micro, Emacs and nano get `+line`, or use your own `{file}:{line}:{col}` template. A running editor is reused (`editor_reuse`).
- **No editor? sidetty downloads Helix for you:** the official release (about 17 MB, checksum verified) goes into `~/.local/share/sidetty/helix`, without `sudo`, in a window that shows the progress (`Hide`, `Cancel`, `Retry`). Turn it off with `helix_download = false` to get your distribution's install command instead.
- **In place of the preview:** the editor opens where the preview was; quit it and the preview comes back, reloaded.
- **Helix in sidetty's colours:** the downloaded Helix uses a theme that follows your sidetty theme, light or dark, with the same colours as the preview (`themes/helix.toml`). Your own `~/.config/helix/config.toml` always wins.
- **Setup assistant:** new steps to pick an editor and to choose what clicking a file does (preview or editor).

### Diffs that are easier to read
- **Side by side** (before | after) when there is room, one column otherwise; `v` switches, `diff_side_by_side = false` keeps one column.
- **Coloured code** in diffs, like the preview, and **the changed part of each line highlighted**.
- **Jump between changed blocks** with `n` / `p` or the buttons above the diff.

### Preview & Markdown
- **Syntax-coloured preview** for code, with your theme's colours (bat's engine in the terminal flavour, Pygments in the desktop app); `syntax_highlight = false` turns it off.
- **Markdown tab grouped by folder**, with folders you open and close, and a green dot for recently changed files.

### Find, run, and worktrees
- **Quick open** (`Alt+Shift+L`) and **project search** (`Alt+Shift+M`, with `ripgrep` when installed, `git grep` otherwise), also from a search button.
- **Custom commands** (`[[commands]]` in `config.toml`) in the palette.
- **Git worktrees as projects:** create, open and remove worktrees from the project menu, with Git errors explained in plain words.

### One click away
- **Right-click a project** for its common actions (new terminal, open a file, search, worktrees, remove), each with its shortcut.
- **Command palette** also on `Alt+Shift+X` (some desktops keep `Ctrl+Space` for themselves).
- **Quit sidetty** from the screen shown when no terminal is open, without closing the host terminal's other tabs.
- **Pixel logo** in the desktop app too.

### Fixes
- The agent command keeps working after `sidetty-tui` is rebuilt.
- Desktop app: palette arrow keys, a CSS brace and a duplicate method fixed.

---

## Install / Upgrade (Linux)

### `sidetty-tui` (Terminal flavour — Rust, x86_64 Linux)

Download `sidetty-tui-v0.3.0-x86_64-linux.tar.gz` (and `.sha256`) from the assets below:

```sh
sha256sum -c sidetty-tui-v0.3.0-x86_64-linux.tar.gz.sha256
tar xzf sidetty-tui-v0.3.0-x86_64-linux.tar.gz
install -Dm755 sidetty-tui ~/.local/bin/sidetty-tui
sidetty-tui --version
```

Or build from source (Rust 1.85+): see [docs/build-tui.md](https://github.com/LambertMondo/sidetty/blob/main/docs/build-tui.md) ([français](https://github.com/LambertMondo/sidetty/blob/main/docs/build-tui.fr.md)).

### `sidetty` (Desktop app — Python, GTK 4, libadwaita, VTE)

```sh
# Ubuntu 24.04+ / Debian 13+ (see docs/build-gtk.md for Fedora & Arch)
sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91 python3-pygments
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/gtk && ./install.sh
```

If already installed via `./install.sh`, simply run `git pull` in your clone. See [docs/build-gtk.md](https://github.com/LambertMondo/sidetty/blob/main/docs/build-gtk.md) ([français](https://github.com/LambertMondo/sidetty/blob/main/docs/build-gtk.fr.md)).

---

**Full Changelog:** https://github.com/LambertMondo/sidetty/compare/v0.2.0...v0.3.0
