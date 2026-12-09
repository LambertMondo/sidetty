# Compiler la version terminal (Rust)

[English](build-tui.md)

`sidetty-tui` est un binaire unique. Sur un bureau Linux (Wayland ou X11, hors SSH),
il s'ouvre par défaut dans sa propre **fenêtre native sans barre de titre** qui
dessine directement la grille `ratatui`. En SSH, en console Linux (`/dev/tty*`) ou
avec `--tty`, il tourne directement dans ton terminal habituel (Ptyxis, GNOME
Terminal, Kitty, Alacritty, WezTerm, foot…).

## Installation rapide (binaires précompilés)

Chaque [release](https://github.com/LambertMondo/sidetty/releases) fournit des
binaires `sidetty-tui` précompilés pour Linux `x86_64` et `aarch64` :

```sh
# Installateur en 1 ligne (télécharge la dernière release et vérifie l'empreinte SHA-256)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | sh

# Ou via npm / npx (optionalDependencies, sans script postinstall)
npx sidetty
# npm install -g sidetty

# Ou via Cargo (binaire précompilé via cargo-binstall) / Nix
cargo binstall sidetty-tui
# nix run github:LambertMondo/sidetty
```

Ou télécharge l'archive manuellement depuis les [Releases](https://github.com/LambertMondo/sidetty/releases) :

```sh
tar xzf sidetty-tui-*-x86_64-linux.tar.gz   # ou aarch64-linux.tar.gz
install -Dm755 sidetty-tui ~/.local/bin/sidetty-tui
```

## Compiler depuis les sources

**Prérequis**

- Rust **1.85** ou plus récent (édition 2024). Vérifie avec `rustc --version`.
  Les distributions LTS fournissent souvent une version trop ancienne (par
  exemple 1.75 sous Ubuntu 24.04) ; le plus simple pour disposer d'une chaîne à
  jour est [rustup](https://rustup.rs) :

  ```sh
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  . "$HOME/.cargo/env"
  ```

  `-y` permet à `rustup` de cohabiter avec un Rust plus ancien installé par la
  distribution dans `/usr/bin` ; sourcer `$HOME/.cargo/env` (ou rouvrir un
  terminal) place `~/.cargo/bin` en tête du `PATH`.
- Un compilateur/éditeur de liens C (`cc`, par ex. `build-essential` sous
  Ubuntu/Debian, `gcc` sous Fedora, `base-devel` sous Arch) pour lier le
  binaire.
- `git` à l'exécution.
- Aucune bibliothèque de développement supplémentaire : Wayland/X11 sont chargés
  dynamiquement à l'exécution (`dlopen`), le rendu texte (`cosmic-text`) et le
  presse-papiers fonctionnent en Rust pur, avec OSC 52 en repli en mode `--tty`.
  Pour un binaire strictement terminal (sans la fonctionnalité `window`), compile
  avec `cargo build --release --locked --no-default-features`.

**Compiler**

```sh
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/tui
cargo build --release --locked
./target/release/sidetty-tui
```

**Installer**

```sh
# Pour ton utilisateur (~/.local/bin) :
install -Dm755 target/release/sidetty-tui ~/.local/bin/sidetty-tui

# Ou pour tout le système (/usr/local/bin) :
sudo install -Dm755 target/release/sidetty-tui /usr/local/bin/sidetty-tui

# Ou via Cargo (~/.cargo/bin) :
cargo install --locked --path .
```

Vérifie que `~/.local/bin` (ou `~/.cargo/bin`) est bien dans ton `PATH`, puis
teste :

```sh
sidetty-tui --version
```

**Tests**

```sh
cargo test --locked
```

## Fenêtre native borderless et options CLI

Par défaut, quand `$WAYLAND_DISPLAY` ou `$DISPLAY` est présent (et hors SSH),
`sidetty-tui` ouvre sa propre fenêtre sans barre de titre, détachée (`setsid`), et
ferme automatiquement le shell interactif appelant s'il est autonome (jamais dans
`tmux`, un IDE, SSH, Sidetty ou quand d'autres tâches tournent).

```sh
sidetty-tui                     # auto : fenêtre borderless sur bureau, terminal en SSH/console
sidetty-tui --window            # force la fenêtre native borderless
sidetty-tui --tty               # force le mode terminal classique dans le terminal courant
sidetty-tui --keep-terminal     # détache la fenêtre sans fermer le terminal appelant
sidetty-tui --foreground        # reste attaché au processus appelant (sans détachement)
sidetty-tui --replace-terminal  # ferme explicitement le shell parent dès la fenêtre ouverte
sidetty-tui shell-init bash     # affiche un wrapper shell optionnel (bash, zsh ou fish)
```

En mode fenêtre borderless :
- **Déplacer la fenêtre** : glisser la zone vide de la barre d'onglets (en haut) ou la barre d'état (en bas), ou `Super + glisser`.
- **Maximiser / restaurer** : double-clic sur la zone vide de la barre d'onglets.
- **Redimensionner** : glisser les 4 bords ou les 4 coins.
- **Plein écran / zoom / presse-papiers** : `F11`, `Ctrl++` / `Ctrl+-` / `Ctrl+0` (`Ctrl+à` sur AZERTY), `Ctrl+Maj+C` / `Ctrl+Maj+V` (`Maj+Inser`).
- **Police** : utilise `font` de `~/.config/sidetty/config.toml` (ex. `font = "JetBrains Mono 11"`), sinon la police monospace GNOME (`monospace-font-name`).

## En mode terminal (`--tty`)

- **Couleurs** : par défaut, sidetty-tui utilise la palette de ton terminal. Les
  autres thèmes demandent la couleur 24 bits (truecolor), que tous les terminaux
  récents gèrent.
- **Raccourcis** : sidetty-tui utilise **Alt+Maj+lettre** et **Ctrl+Espace**. Si
  ton terminal en réserve un, change-le dans ses réglages, ou passe par la palette
  de commandes et les boutons cliquables (◫ droite, ⊟ bas, ☰ commandes).
- **Souris** : sidetty-tui capte la souris (clics, molette, redimensionnement par
  glisser, sélection). Garde **Maj** enfoncée pour utiliser la sélection de ton
  terminal à la place.
- **Copier** : le texte sélectionné va dans le presse-papiers du bureau par
  X11/XWayland. Dans une session Wayland sans XWayland, sidetty envoie OSC 52 à ton
  terminal, qui copie s'il le gère.

## Organisation

```
tui/
  Cargo.toml
  src/
    main.rs      point d'entrée, sélection fenêtre borderless / terminal et boucle TTY
    launch.rs    analyse CLI, détection desktop/SSH, détachement (`setsid`) et fermeture du shell appelant
    window/      fenêtre native borderless (`winit`, `softbuffer`, `cosmic-text`, dessin procédural, entrées)
    app.rs       état, clavier, souris, palette, opérations git en arrière-plan
    ui.rs        dessin : barre latérale, onglets, terminaux, fenêtres, diffs
    pane.rs      terminal intégré (PTY + émulateur Alacritty), sélection
    keys.rs      touches et souris → séquences envoyées aux programmes
    layout.rs    arbre de division (n panneaux redimensionnables par niveau)
    links.rs     repérage des URL, chemins et commits, étiquettes clavier
    git.rs       appels à git et analyse de leurs sorties
    agents.rs    découverte des agents, lecture des journaux et rendu des discussions
    agent_cli.rs lanceur `sidetty-tui agent` pour les outils en arrière-plan
    files.rs     listage de dossiers, ignorés git, documents Markdown, lecture d'aperçu
    markdown.rs  analyse Markdown (pulldown-cmark) et rendu ratatui
    graph.rs     graphe des commits en caractères de dessin
    config.rs    lit et met à jour ~/.config/sidetty/config.toml
    setup.rs     état et logique de l'assistant de premier lancement
    state.rs     état persistant de l'interface (~/.config/sidetty/tui-state.json)
    themes.rs    lit assets/themes.toml (lien vers ../themes/themes.toml, intégré au binaire)
    i18n.rs      lit assets/i18n/ (liens vers ../i18n/, intégrés au binaire)
    util.rs      chemins, dates relatives, nettoyage de l'environnement, presse-papiers
    logo.rs      le logo dessiné dans les espaces vides
```
