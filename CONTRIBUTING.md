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
3. **Shared themes and translations** live in `themes/themes.toml` (plus the Helix theme,
   `themes/helix.toml`) and `i18n/`. Both flavours read those files. Every user-visible string must go through `tr`
   (`i18n::tr` / `trf` / `tr_n` / `n_` in Rust, `i18n.tr` / `tr_n` / `N_` in Python).

## Shared test data (parity)

When both flavours must behave exactly the same, they are checked against the
same files in `tests/fixtures/`:

- `tests/fixtures/agents/`: Claude Code transcripts and generic agent records,
  with the expected conversation entries in `expected/`; `conversations/` adds
  `claude -p`, `agy` and `codex exec --json` logs (and an `agy` transcript). Expected files
  write one entry as `<kind>|<first line>` followed by `+|<line>` per extra line.
- `tests/fixtures/markdown/`: Markdown documents (`<case>.md`) and the document
  model both flavours must produce (`<case>.json`). The terminal flavour uses
  pulldown-cmark and is the reference; the desktop app has its own small parser
  (standard library only) that must give the same model.
- `tests/fixtures/config/`: `config.toml` targeted update cases (`cases.toml`,
  `NN-name.input.toml` / `NN-name.expected.toml`) used to verify identical
  behaviour of `set_config_values` on both sides.
- `tests/fixtures/links/`: terminal lines and expected clickable spans
  (`cases.toml`, URLs, file paths with optional `:line:col`, and commit hashes)
  checked against both `find_links` implementations and the desktop app's VTE
  expressions.

To add a Markdown case, write `<case>.md`, produce `<case>.json` from the Rust
parser, **read it by hand** to make sure it is right, then run both test suites:
they go through every case of the folder. Keep personal data (home paths, names,
tokens) out of fixtures.

## Translations

French is the source language; `i18n/en.toml` holds the English catalog shared by
both flavours.

To add a new language `<code>`:
1. Create `i18n/<code>.toml` translating every key from `i18n/en.toml` (keeping the
   exact same `{placeholders}`), and add `i18n/commit_prompt.<code>.txt`.
2. Register `<code>` in both flavours (`tui/src/i18n.rs`, `tui/src/config/mod.rs`,
   `gtk/sidetty/i18n.py`, `gtk/sidetty/config/__init__.py`) and add relative symlinks in
   `gtk/sidetty/data/i18n/` so wheels include the new files.
3. Run the tests on both sides (`cargo test` in `tui/` and
   `python3 -m unittest discover -s tests -v` in `gtk/`): they check catalog
   completeness, placeholders and fixed dialog widths.

## Wanted

- **macOS and Windows ports.** The terminal flavour is the natural candidate:
  `alacritty_terminal`, `crossterm` and `ratatui` already support both. The
  Linux-specific parts are in `tui/src/terminal/pane.rs` (`/proc` for the current folder and
  the foreground process, `tcgetpgrp`) and `tui/src/git/mod.rs` (`setsid` before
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

For scripts or automated tests that drive the UI with a fresh temporary
configuration directory, export `SIDETTY_NO_SETUP=1` so the first-run setup
assistant does not intercept input.

Users get the desktop app from the release archive that `python3 gtk/package.py`
builds (the CI builds it on every push): it holds the files of `gtk/sidetty/`
tracked by git, so a new data file ships as soon as git tracks it.

Please keep pull requests focused, describe how you tested them, and include a
screenshot for visual changes.

### Code layout

Both flavours use the same folders, so a feature lives at the same place on each
side (`tui/src/git/worktree.rs` and `gtk/sidetty/git/worktree.py`):

| Folder | What it holds |
| :--- | :--- |
| `launch/` | Start-up: window or terminal mode (terminal flavour), sidetty launched inside sidetty, update check |
| `config/` | `config.toml` settings, saved state and sessions, themes, the first-run assistant's logic |
| `git/` | Git through its command line, without UI: status and branches, worktrees, commit graph lanes, diff model |
| `agents/` | Agent discovery and the `agent` sub-command |
| `files/` | A project's files: listing, fuzzy quick open, content search, opening in your editor |
| `text/` | Markdown to the shared document model, links in terminal lines, syntax colouring |
| `terminal/` | Embedded terminals: PTY and emulator, splits, keys (terminal flavour); history and long commands (desktop app) |
| `ui/` | Drawing: `ui/mod.rs` (terminal flavour), GTK widgets in `sidebar/`, `tabs/` and `dialogs/` (desktop app) |
| `window/` | The terminal flavour's native borderless window (winit, softbuffer, cosmic-text) |

At the top stay the entry point (`main.rs`, `__main__.py`), the application state
and events (`app.rs`; `app.py` and `window.py`), `i18n` and `util`. A folder's main
module is its `mod.rs` or `__init__.py` (`crate::git`, `sidetty.git`). In the
desktop app, only `ui/`, `app.py`, `window.py` and `util.py` import GTK, so the
tests run without it: keep logic you want to test out of `ui/`.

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
3. **Thèmes et traductions partagés** sont dans `themes/themes.toml` (avec le thème de
   Helix, `themes/helix.toml`) et `i18n/`, lus par les deux versions. Tout texte visible par l'utilisateur passe par `tr`
   (`i18n::tr` / `trf` / `tr_n` / `n_` en Rust, `i18n.tr` / `tr_n` / `N_` en Python).

## Données de test partagées (parité)

Quand les deux versions doivent se comporter exactement de la même façon, elles
sont vérifiées sur les mêmes fichiers, dans `tests/fixtures/` :

- `tests/fixtures/agents/` : journaux de Claude Code et fiches d'agents
  génériques, avec les entrées de discussion attendues dans `expected/` ;
  `conversations/` ajoute des journaux de `claude -p`, d'`agy` et de `codex exec --json` (et
  un transcript `agy`). Les fichiers attendus écrivent une entrée sous la forme
  `<type>|<1re ligne>` suivie de `+|<ligne>` pour chaque ligne en plus.
- `tests/fixtures/markdown/` : documents Markdown (`<cas>.md`) et le modèle de
  document que les deux versions doivent produire (`<cas>.json`). La version
  terminal utilise pulldown-cmark et sert de référence ; l'application de bureau
  a son propre petit analyseur (bibliothèque standard seulement), qui doit donner
  le même modèle.
- `tests/fixtures/config/` : cas de mise à jour ciblée de `config.toml`
  (`cases.toml`, `NN-nom.input.toml` / `NN-nom.expected.toml`) utilisés pour
  vérifier le comportement identique de `set_config_values` des deux côtés.
- `tests/fixtures/links/` : lignes de terminal et liens attendus (`cases.toml`,
  URL, chemins de fichiers avec `:ligne:colonne` facultatif et identifiants de
  commit) vérifiés sur les deux implémentations de `find_links` ainsi que sur
  les expressions VTE de l'application de bureau.

Pour ajouter un cas Markdown, écris `<cas>.md`, produis `<cas>.json` avec
l'analyseur Rust, **relis-le à la main** pour t'assurer qu'il est juste, puis lance
les deux séries de tests : elles parcourent tous les cas du dossier. Ne mets pas de
données personnelles (chemins personnels, noms, jetons) dans les fixtures.

## Traductions

Le français est la langue source ; `i18n/en.toml` contient le catalogue anglais
partagé par les deux versions.

Pour ajouter une langue `<code>` :
1. Crée `i18n/<code>.toml` avec toutes les clés de `i18n/en.toml` (en gardant
   exactement les mêmes `{placeholders}`), ainsi que `i18n/commit_prompt.<code>.txt`.
2. Enregistre `<code>` dans les deux versions (`tui/src/i18n.rs`, `tui/src/config/mod.rs`,
   `gtk/sidetty/i18n.py`, `gtk/sidetty/config/__init__.py`) et ajoute les liens symboliques
   relatifs dans `gtk/sidetty/data/i18n/` pour l'empaquetage en wheel.
3. Lance les tests des deux côtés (`cargo test` dans `tui/` et
   `python3 -m unittest discover -s tests -v` dans `gtk/`) : ils vérifient la
   complétude du catalogue, les placeholders et la taille des fenêtres fixes.

## Contributions recherchées

- **Portages macOS et Windows.** La version terminal est la candidate naturelle :
  `alacritty_terminal`, `crossterm` et `ratatui` gèrent déjà les deux. Les parties
  propres à Linux sont dans `tui/src/terminal/pane.rs` (`/proc` pour le dossier courant et
  le programme au premier plan, `tcgetpgrp`) et `tui/src/git/mod.rs` (`setsid` avant de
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

Pour les scripts ou tests automatisés qui pilotent l'interface avec un dossier
de configuration temporaire neuf, exporte `SIDETTY_NO_SETUP=1` afin que
l'assistant de premier lancement n'intercepte pas les entrées.

Les utilisateurs reçoivent l'application de bureau dans l'archive de release que
construit `python3 gtk/package.py` (la CI la construit à chaque push) : elle
contient les fichiers de `gtk/sidetty/` suivis par git, donc un nouveau fichier de
données y entre dès que git le suit.

Merci de garder des pull requests ciblées, de décrire comment tu les as testées et
de joindre une capture pour les changements visuels.

### Organisation du code

Les deux versions utilisent les mêmes dossiers : une fonction se trouve au même
endroit de chaque côté (`tui/src/git/worktree.rs` et `gtk/sidetty/git/worktree.py`).

| Dossier | Contenu |
| :--- | :--- |
| `launch/` | Démarrage : mode fenêtre ou terminal (version terminal), sidetty lancé dans sidetty, nouvelles versions |
| `config/` | Réglages de `config.toml`, état et sessions sauvegardés, thèmes, logique de l'assistant de premier lancement |
| `git/` | Git par sa ligne de commande, sans interface : état et branches, worktrees, couloirs du graphe, modèle de diff |
| `agents/` | Découverte des agents et sous-commande `agent` |
| `files/` | Les fichiers d'un projet : listage, ouverture rapide approximative, recherche dans le contenu, ouverture dans l'éditeur |
| `text/` | Markdown vers le modèle commun, liens dans les lignes de terminal, coloration syntaxique |
| `terminal/` | Terminaux intégrés : PTY et émulateur, divisions, touches (version terminal) ; historique et commandes longues (application de bureau) |
| `ui/` | Dessin : `ui/mod.rs` (version terminal), widgets GTK dans `sidebar/`, `tabs/` et `dialogs/` (application de bureau) |
| `window/` | La fenêtre native borderless de la version terminal (winit, softbuffer, cosmic-text) |

Restent à la racine le point d'entrée (`main.rs`, `__main__.py`), l'état de
l'application et ses événements (`app.rs` ; `app.py` et `window.py`), `i18n` et
`util`. Le module principal d'un dossier est son `mod.rs` ou son `__init__.py`
(`crate::git`, `sidetty.git`). Dans l'application de bureau, seuls `ui/`, `app.py`,
`window.py` et `util.py` importent GTK, et les tests tournent sans : garde hors de
`ui/` la logique que tu veux tester.
