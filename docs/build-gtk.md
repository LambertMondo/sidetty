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

## Run from the source tree

```sh
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/gtk
./bin/sidetty            # or: /usr/bin/python3 -m sidetty
```

`bin/sidetty` always uses the system Python (`/usr/bin/python3`), where PyGObject
is installed, even if a virtualenv is active in your shell.

## Install for your user

```sh
./install.sh
```

This creates the `sidetty` command in `~/.local/bin` (a link to the source tree,
so `git pull` is enough to update) and adds sidetty to your applications menu.
To remove it: `./install.sh --uninstall`. Your settings stay in
`~/.config/sidetty`.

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
  install.sh         user install: command + desktop entry + icon
  data/              desktop entry template
  sidetty/           the Python package
    app.py           GTK application, shortcuts, first-run dispatch
    window.py        main window, projects, git refresh, palette, themes
    first_run.py     first-run assistant logic (no gi)
    config_edit.py   targeted config.toml writer (no gi)
    setup_window.py  first-run assistant GTK window (6 steps, live previews)
    project_view.py  tabs of a project (terminals, diffs)
    terminal.py      VTE terminal, splits, full-screen pane
    git_panel.py     source control: branch, sync, commit, changes, tabs
    files_panel.py   project file tree and Markdown documents list
    files.py         directory listing, git-ignored paths, Markdown discovery, preview reader
    markdown.py      Markdown parser (standard library) to the shared model
    md_view.py       preview column (Markdown and plain text rendering)
    graph_view.py    commit graph
    gitrepo.py       calls to git and parsing of their output
    palette.py       command palette
    themes.py        reads ../../themes/themes.toml
    i18n.py          reads ../../i18n/ (translations and commit prompts)
    logo.py          the logo drawn in empty spaces
```
