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

- Rust **1.85** ou plus récent (édition 2024). Le plus simple est de passer par
  [rustup](https://rustup.rs). Certaines distributions fournissent aussi un
  `cargo` assez récent.
- `git` à l'exécution.
- Aucune autre bibliothèque système : le presse-papiers passe par X11/XWayland en
  Rust pur, avec OSC 52 en repli.

**Compiler**

```sh
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/tui
cargo build --release
./target/release/sidetty-tui
```

**Installer**

```sh
install -Dm755 target/release/sidetty-tui ~/.local/bin/sidetty-tui
# ou
cargo install --path .
```

**Tests**

```sh
cargo test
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
    main.rs     boucle principale (événements, rendu limité à 60 images/s)
    app.rs      état, clavier, souris, palette, opérations git en arrière-plan
    ui.rs       dessin : barre latérale, onglets, terminaux, fenêtres, diffs
    pane.rs     terminal intégré (PTY + émulateur Alacritty), sélection
    keys.rs     touches et souris → séquences envoyées aux programmes
    layout.rs   arbre de division (n panneaux redimensionnables par niveau)
    git.rs      appels à git et analyse de leurs sorties
    files.rs    listage de dossiers, ignorés git, documents Markdown, lecture d'aperçu
    markdown.rs analyse Markdown (pulldown-cmark) et rendu ratatui
    graph.rs    graphe des commits en caractères de dessin
    config.rs   lit et met à jour ~/.config/sidetty/config.toml
    setup.rs    état et logique de l'assistant de premier lancement
    state.rs    état persistant de l'interface (~/.config/sidetty/tui-state.json)
    themes.rs   lit ../themes/themes.toml (intégré au binaire)
    i18n.rs     lit ../i18n/ (traductions et consignes de commit, intégrées au binaire)
    logo.rs     le logo dessiné dans les espaces vides
```
