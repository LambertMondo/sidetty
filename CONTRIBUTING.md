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
3. **Shared themes and translations** live in `themes/themes.toml` and `i18n/`.
   Both flavours read those files. Every user-visible string must go through `tr`
   (`i18n::tr` / `trf` / `tr_n` / `n_` in Rust, `i18n.tr` / `tr_n` / `N_` in Python).

## Translations

French is the source language; `i18n/en.toml` holds the English catalog shared by
both flavours.

To add a new language `<code>`:
1. Create `i18n/<code>.toml` translating every key from `i18n/en.toml` (keeping the
   exact same `{placeholders}`), and add `i18n/commit_prompt.<code>.txt`.
2. Register `<code>` in both flavours (`tui/src/i18n.rs`, `tui/src/config.rs`,
   `gtk/sidetty/i18n.py`, `gtk/sidetty/config.py`) and add relative symlinks in
   `gtk/sidetty/data/i18n/` so wheels include the new files.
3. Run the tests on both sides (`cargo test` in `tui/` and
   `python3 -m unittest discover -s tests -v` in `gtk/`): they check catalog
   completeness, placeholders and fixed dialog widths.

## Wanted

- **macOS and Windows ports.** The terminal flavour is the natural candidate:
  `alacritty_terminal`, `crossterm` and `ratatui` already support both. The
  Linux-specific parts are in `tui/src/pane.rs` (`/proc` for the current folder and
  the foreground process, `tcgetpgrp`) and `tui/src/git.rs` (`setsid` before
  running git). The desktop app depends on VTE, which does not exist on Windows.
- **Translations.** English and French are supported; other languages are welcome.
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
3. **Thèmes et traductions partagés** sont dans `themes/themes.toml` et `i18n/`,
   lus par les deux versions. Tout texte visible par l'utilisateur passe par `tr`
   (`i18n::tr` / `trf` / `tr_n` / `n_` en Rust, `i18n.tr` / `tr_n` / `N_` en Python).

## Traductions

Le français est la langue source ; `i18n/en.toml` contient le catalogue anglais
partagé par les deux versions.

Pour ajouter une langue `<code>` :
1. Crée `i18n/<code>.toml` avec toutes les clés de `i18n/en.toml` (en gardant
   exactement les mêmes `{placeholders}`), ainsi que `i18n/commit_prompt.<code>.txt`.
2. Enregistre `<code>` dans les deux versions (`tui/src/i18n.rs`, `tui/src/config.rs`,
   `gtk/sidetty/i18n.py`, `gtk/sidetty/config.py`) et ajoute les liens symboliques
   relatifs dans `gtk/sidetty/data/i18n/` pour l'empaquetage en wheel.
3. Lance les tests des deux côtés (`cargo test` dans `tui/` et
   `python3 -m unittest discover -s tests -v` dans `gtk/`) : ils vérifient la
   complétude du catalogue, les placeholders et la taille des fenêtres fixes.

## Contributions recherchées

- **Portages macOS et Windows.** La version terminal est la candidate naturelle :
  `alacritty_terminal`, `crossterm` et `ratatui` gèrent déjà les deux. Les parties
  propres à Linux sont dans `tui/src/pane.rs` (`/proc` pour le dossier courant et
  le programme au premier plan, `tcgetpgrp`) et `tui/src/git.rs` (`setsid` avant de
  lancer git). L'application de bureau dépend de VTE, qui n'existe pas sous Windows.
- **Traductions.** L'anglais et le français sont pris en charge ; d'autres langues
  sont les bienvenues.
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
