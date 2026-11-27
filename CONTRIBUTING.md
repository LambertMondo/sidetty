# Contributing to sidetty

[Version française plus bas](#contribuer-à-sidetty)

Thanks for your interest! Issues and pull requests are welcome.

## Ground rules

1. **Feature parity.** sidetty has two flavours, the desktop app (`gtk/`) and the
   terminal flavour (`tui/`). A user-facing feature should land in both, with the
   same name in the command palette and the same Alt+Shift shortcut. If you can
   only do one side, say so in the pull request and someone can pick up the other.
2. **Stay light.** No heavy dependency, no background service. Git is always called
   through its command line, off the UI thread.
3. **Shared themes** live in `themes/themes.toml`. Both flavours read that file.

## Wanted

- **macOS and Windows ports.** The terminal flavour is the natural candidate:
  `alacritty_terminal`, `crossterm` and `ratatui` already support both. The
  Linux-specific parts are in `tui/src/pane.rs` (`/proc` for the current folder and
  the foreground process, `tcgetpgrp`) and `tui/src/git.rs` (`setsid` before
  running git). The desktop app depends on VTE, which does not exist on Windows.
- **Translations.** The interface is in French; an English (or any other) UI would
  help a lot.
- Distribution packages (Flatpak, AUR, Debian…).

## Development

```sh
# desktop app
cd gtk && ./bin/sidetty
python3 -m unittest discover -s tests -v

# terminal flavour
cd tui && cargo run
cargo test
```

Please keep pull requests focused, describe how you tested them, and include a
screenshot for visual changes.

---

# Contribuer à sidetty

Merci de ton intérêt ! Les tickets et les pull requests sont les bienvenus.

## Règles de base

1. **Parité des fonctions.** sidetty existe en deux versions, l'application de
   bureau (`gtk/`) et la version terminal (`tui/`). Une fonction visible doit
   arriver dans les deux, avec le même nom dans la palette de commandes et le même
   raccourci Alt+Maj. Si tu ne peux faire qu'un côté, indique-le dans la pull
   request : quelqu'un pourra reprendre l'autre.
2. **Rester léger.** Pas de dépendance lourde, pas de service en arrière-plan. Git
   est toujours appelé en ligne de commande, hors du fil de l'interface.
3. **Les thèmes partagés** sont dans `themes/themes.toml`, lu par les deux versions.

## Contributions recherchées

- **Portages macOS et Windows.** La version terminal est la candidate naturelle :
  `alacritty_terminal`, `crossterm` et `ratatui` gèrent déjà les deux. Les parties
  propres à Linux sont dans `tui/src/pane.rs` (`/proc` pour le dossier courant et
  le programme au premier plan, `tcgetpgrp`) et `tui/src/git.rs` (`setsid` avant de
  lancer git). L'application de bureau dépend de VTE, qui n'existe pas sous Windows.
- **Traductions.** L'interface est en français ; une interface en anglais (ou dans
  une autre langue) aiderait beaucoup.
- Des paquets pour les distributions (Flatpak, AUR, Debian…).

## Développement

```sh
# application de bureau
cd gtk && ./bin/sidetty
python3 -m unittest discover -s tests -v

# version terminal
cd tui && cargo run
cargo test
```

Merci de garder des pull requests ciblées, de décrire comment tu les as testées et
de joindre une capture pour les changements visuels.
