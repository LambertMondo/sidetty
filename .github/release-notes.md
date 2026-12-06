**sidetty v0.4.0** — *The terminal in the middle. Git on the side.*

This release makes `nano` the default editor, so opening a file works out of the box on almost any Linux system, and fixes a long list of bugs found in a full review of both flavours. As always, both flavours get the same features — **sidetty** (GTK 4 desktop app) and **sidetty-tui** (100% terminal).

---

## Highlights

### Editor: `nano` by default
- **Works out of the box:** with no `editor`, `$VISUAL` or `$EDITOR`, sidetty opens files in `nano`, pre-installed on almost every Linux system. Without a `~/.nanorc` of your own, it starts with line numbers, mouse and auto-indent, and keeps your system's syntax colours. A Helix already downloaded by sidetty still comes first.
- **One `nano` per project:** with `editor_reuse = true`, the next file opens in the running `nano` (multibuffer, `-F`). If that file is the one on screen, `nano` just jumps to the line; another file opens in a new buffer. A `nano` started without `-F` is never reused, so a file is never pasted into the text you are editing.
- **Setup assistant:** `nano (recommended)` comes first, with each editor's essential shortcuts shown under it.
- **Shortcut reminder:** while an editor is open (`nano`, `hx`, `vim`/`nvim`, `micro`, `emacs`, `kak`), the terminal flavour shows its essential shortcuts in the status bar; the desktop app shows them when the editor opens.
- **In place of the preview, from everywhere:** whatever opens the file, the editor takes the preview's place, and both the preview and your previous tab come back when you quit it. Editors started with `exec` are recognised.

### Kitty keyboard protocol (terminal flavour)
- **Kitty keyboard protocol in panes:** programs that ask for it (Helix, for example) get `Esc`, `Shift+Enter`, modified `Tab`/`Backspace` and `Ctrl`/`Alt` keys without ambiguity. `Ctrl+\`, `Ctrl+]`, `Ctrl+^` and `Ctrl+_` keep working when your host terminal does not support the protocol.

### Fixes
- **Diffs:** merge diffs get the right line numbers; `\ No newline at end of file` no longer breaks the side-by-side view; very long files (over 99,999 lines) get a wide enough line-number column; new scripts without an extension are coloured from their `#!` line.
- **Preview & Markdown:** a named pipe or socket can no longer freeze the preview; two desktop-app crashes in the Markdown reader are fixed (odd HTML entities, nested emphasis); a conflicted Markdown file is listed once.
- **Settings:** editing `config.toml` from sidetty keeps quoted keys and multi-line strings intact; broken or huge values in `config.toml` and `state.json` are ignored or bounded instead of crashing; `poll_interval` now goes from `1` to `3600` seconds in both flavours.
- **Git & search:** a Git command that times out is stopped with all its children; search results highlight with smart case in `git grep` too.
- **Agents:** the agent log gets whole lines only, so a line from the output and a line from the errors never get mixed; symlinks leading outside an agent's folder are refused; a failed launch leaves no empty agent behind.
- **Terminal flavour:** closing tabs keeps the right one selected; dragging a split no longer squashes panes; paste works in the palette and the branches window; the help window scrolls; narrow windows draw correctly; sidetty exits cleanly when its input closes.
- **Desktop app:** fixed a crash when quitting the editor that replaced the preview; closing a terminal early leaves no shell behind; switching projects during a Git action no longer applies it to the wrong project; the AI commit message cannot be generated twice at once; `install.sh` writes a valid desktop entry for paths with spaces or special characters.
- **Helix download:** cancelling and retrying are safer, and two installs can no longer overlap.

---

## Install / Upgrade (Linux)

### `sidetty-tui` (Terminal flavour — Rust, x86_64 Linux)

Download `sidetty-tui-v0.4.0-x86_64-linux.tar.gz` (and `.sha256`) from the assets below:

```sh
sha256sum -c sidetty-tui-v0.4.0-x86_64-linux.tar.gz.sha256
tar xzf sidetty-tui-v0.4.0-x86_64-linux.tar.gz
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

**Full Changelog:** https://github.com/LambertMondo/sidetty/compare/v0.3.0...v0.4.0
