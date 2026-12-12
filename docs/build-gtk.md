# Building the desktop app (GTK)

[Français](build-gtk.fr.md)

The desktop app is a Python program. Nothing needs to be compiled; it only needs
GTK 4, libadwaita and VTE with their Python bindings, all of which your
distribution provides.

## Requirements

| Component | Minimum | Notes |
|---|---|---|
| Linux | any recent distribution | VTE (the GNOME terminal engine) is not available on Windows |
| Python | 3.11 | uses `tomllib` |
| GTK | 4.12 | |
| libadwaita | 1.5 | 1.8+ for the keyboard-shortcuts window, otherwise the command palette replaces it |
| VTE for GTK 4 | 0.76 | the `Vte-3.91` typelib |
| PyGObject, pycairo | distribution packages | |
| git | 2.30 | |

## Install the dependencies

**Ubuntu 24.04+ / Debian 13+** (tested on Ubuntu 26.04):

```sh
sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91 python3-pygments
```

**Fedora 40+** (not tested by the author):

```sh
sudo dnf install git python3-gobject python3-cairo gtk4 libadwaita vte291-gtk4 python3-pygments
```

**Arch Linux** (not tested by the author):

```sh
sudo pacman -S git python-gobject python-cairo gtk4 libadwaita vte4 python-pygments
```

Check that everything is found:

```sh
/usr/bin/python3 -c 'import gi; gi.require_version("Gtk","4.0"); gi.require_version("Adw","1"); gi.require_version("Vte","3.91"); print("ok")'
```

## Install a release (recommended)

```sh
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh
```

The installer checks the dependencies above, then downloads only the desktop
app from the latest release: `sidetty-gtk-vX.Y.Z.tar.gz` (about 220 KB, the same
for every architecture) and its SHA-256 checksum. It keeps the app in
`~/.local/share/sidetty/desktop/vX.Y.Z` and adds the `sidetty` command to
`~/.local/bin`, the applications menu entry and the icon. No root rights needed.

- **Update:** run the same command again. The `Install` button of the update
  notice types it for you. The previous version stays until the next update,
  since it may still be running.
- **A given version:** `SIDETTY_VERSION=v0.6.0` before `sh`.
- **A downloaded archive:** `sh install-gtk.sh --archive sidetty-gtk-v0.6.0.tar.gz`
  (checked against the `.sha256` file next to it).
- **Uninstall:** add `-s -- --uninstall` after `sh`. Your settings stay in
  `~/.config/sidetty`.

## Run from the source tree

```sh
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/gtk
./bin/sidetty            # or: /usr/bin/python3 -m sidetty
```

`bin/sidetty` always uses the system Python (`/usr/bin/python3`), where PyGObject
is installed, even if a virtualenv is active in your shell.

## Install from the source tree

```sh
./install.sh
```

This creates the `sidetty` command in `~/.local/bin` (a link to the source tree,
so `git pull` is enough to update) and adds sidetty to your applications menu.
It takes the place of a release installed with `install-gtk.sh`, and the other
way round. To remove it: `./install.sh --uninstall`. Your settings stay in
`~/.config/sidetty`.

`python3 gtk/package.py` builds the release archive and its checksum in `dist/`
from the files tracked by git, with the shared themes and translations copied in.
The release workflow runs it for each `v*` tag and refuses a tag that is not the
app's version.

## Troubleshooting

- **`Namespace Vte not available for version 3.91`**: the GTK 4 build of VTE is
  missing (`gir1.2-vte-3.91`, `vte291-gtk4` or `vte4` depending on the distribution).
- **`No module named 'gi'`**: you are running another Python (a virtualenv, pyenv,
  conda…). Use `bin/sidetty` or `/usr/bin/python3 -m sidetty`.
- **The window opens but git stays empty**: check that `git` is in your `PATH` and
  that the folder is a repository (otherwise the panel offers to initialise one).

## Layout

```
gtk/
  bin/sidetty        launcher (system Python)
  install.sh         user install: command + desktop entry + icon (also inside the release archive)
  package.py         builds the release archive sidetty-gtk-vX.Y.Z.tar.gz
  data/              desktop entry template
  sidetty/           the Python package
    __main__.py      entry point (`python3 -m sidetty`, `sidetty agent`)
    app.py           GTK application, shortcuts, first-run dispatch
    window.py        main window, projects, git refresh, palette, themes
    launch/          sidetty-tui started from a sidetty terminal, new versions
    config/          config.toml, saved state and sessions, themes, first-run logic
    git/             calls to git and parsing of their output, worktrees, graph lanes, diff model
    agents/          agent discovery and the `sidetty agent` launcher
    files/           file listing, Markdown discovery, quick open, project search, editor
    text/            Markdown parser to the shared model, links, syntax highlighting
    terminal/        terminal history and long-command tracking
    ui/              GTK widgets: sidebar/, tabs/ (terminals, agents, diffs, preview), dialogs/
    i18n.py          reads data/i18n/ (translations and commit prompts)
    util.py          background tasks and small GTK helpers
    data/            style sheet, icons, and links to the shared themes and translations
```

Outside `ui/`, only `app.py`, `window.py` and `util.py` import GTK: the tests run
without it. See [CONTRIBUTING.md](../CONTRIBUTING.md#code-layout) for the folders
shared with the terminal flavour.
