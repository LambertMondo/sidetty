# Compiler la version terminal (Rust)

[English](build-tui.md)

`sidetty-tui` est un binaire unique. Il tourne dans ton terminal habituel
(Ptyxis, GNOME Terminal, Kitty, Alacritty, WezTerm, foot…) et prend tout l'écran,
comme une application terminal en plein écran.

## Télécharger un binaire

Chaque [release](https://github.com/LambertMondo/sidetty/releases) fournit un
binaire `sidetty-tui` pour Linux x86_64 :

```sh
tar xzf sidetty-tui-*-x86_64-linux.tar.gz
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
- Aucune bibliothèque de développement supplémentaire : le presse-papiers passe
  par X11/XWayland en Rust pur, avec OSC 52 en repli.

**Compiler**

```sh
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/tui
cargo build --release --locked
./target/release/sidetty-tui
```

**Installer**

```sh
install -Dm755 target/release/sidetty-tui ~/.local/bin/sidetty-tui
# ou (installe dans ~/.cargo/bin)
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

## Ton terminal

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
    main.rs      boucle principale (événements, rendu limité à 60 images/s)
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
    themes.rs    lit ../themes/themes.toml (intégré au binaire)
    i18n.rs      lit ../i18n/ (traductions et consignes de commit, intégrées au binaire)
    util.rs      chemins, dates relatives, nettoyage de l'environnement, presse-papiers
    logo.rs      le logo dessiné dans les espaces vides
```
