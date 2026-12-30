<div align="center">
  <img width="547" height="162" alt="Capture d’écran du 2026-11-28 00-53-44" src="https://github.com/user-attachments/assets/4e8c0241-da02-4aa2-8d93-1f63e1717074" />

  <h1>sidetty</h1>
  <p>Le terminal au milieu. Git sur le côté - un espace de travail léger sous Linux pour les agents de code et les outils en ligne de commande.</p>

  <!-- Badges -->
  <a href="https://github.com/LambertMondo/sidetty/actions/workflows/ci.yml"><img src="https://github.com/LambertMondo/sidetty/actions/workflows/ci.yml/badge.svg" alt="Statut du build"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-8b5cf6" alt="Licence"></a>
  <a href="https://github.com/LambertMondo/sidetty/releases"><img src="https://img.shields.io/github/v/release/LambertMondo/sidetty?display_name=tag" alt="Version"></a>
  <img src="https://img.shields.io/badge/plateforme-Linux-f97316" alt="Plateforme : Linux">
  <a href="README.md"><img src="https://img.shields.io/badge/read_in-english-555" alt="English"></a>
</div>

<br />

<p align="center"><img src="docs/screenshots/demo-fr.gif" alt="sidetty-tui en action : splits, Git en direct, commit rédigé par Claude, aperçu Markdown, agents, palette et thèmes" width="960"></p>

<!-- Aperçu visuel : les deux versions côte à côte -->
| **sidetty** (application de bureau - GTK 4) | **sidetty-tui** (100 % terminal - Rust) |
| :---: | :---: |
| ![sidetty, application de bureau](docs/screenshots/gui-dark-fr.png) | ![sidetty-tui dans un terminal](docs/screenshots/tui-overview-fr.png) |

## Sommaire
- [Fonctions](#fonctions)
- [Démarrer](#démarrer)
- [Utilisation et raccourcis](#utilisation-et-raccourcis)
- [Développement distant et SSH](#développement-distant-et-ssh)
- [Réglages](#réglages)
- [À savoir](#à-savoir)
- [Contribuer](#contribuer)
- [Remerciements](#remerciements)
- [Licence](#licence)

## Fonctions

- **De vrais terminaux au centre :** onglets, divisions à droite ou en bas à volonté, plein écran d'un panneau, recherche dans l'historique, liens/chemins/commits cliquables, étiquettes clavier (`Alt+Maj+U`) et restauration par projet (`claude --continue` prérempli là où Claude Code tournait).
- **Arbre Git et graphe des commits en direct :** rafraîchissement automatique, indexation/annulation, diffs côte à côte ou en une colonne (code coloré, mots modifiés surlignés), sélecteur de branches, fusion/rebase/remise, graphe des commits et rédaction facultative du message de commit par IA.
- **Panneau Agents et aperçu Markdown en direct :** détection automatique sans réglage des sous-agents Claude Code, lanceur intégré (`sidetty-tui agent`) pour tout autre outil (`agy`, `codex exec`…), et colonne d'aperçu en lecture seule qui se recharge pendant que les agents écrivent.
- **Mêmes fonctions, deux versions :** raccourcis `Alt+Maj`, palette de commandes (`Ctrl+Espace` ou `Alt+Maj+X`), thèmes partagés, traductions FR/EN et fichier `~/.config/sidetty/config.toml` commun.

| | **sidetty** (application de bureau) | **sidetty-tui** (Rust : fenêtre borderless ou terminal) |
| :--- | :--- | :--- |
| **Tourne** | Dans sa propre fenêtre (GTK 4) | Fenêtre native sans barre de titre sur bureau, ou dans ton terminal (SSH / `--tty`) |
| **Fait avec** | Python, GTK 4, libadwaita, VTE | Rust, ratatui, alacritty_terminal, winit, softbuffer, cosmic-text |
| **Mémoire** | ~145 Mo | **~30 Mo** (fenêtre) · **~10 Mo** (`--tty`) |
| **Plateforme** | Linux | Linux |

<details>
<summary><strong>Captures d'écran :</strong> diffs, agents, aperçu Markdown, palette de commandes et thèmes partagés</summary>

| | |
| :---: | :---: |
| ![Diff et thème clair (bureau)](docs/screenshots/gui-light-diff-fr.png)<br>*Diff et thème clair (bureau)* | ![Palette de commandes (bureau)](docs/screenshots/gui-palette-fr.png)<br>*Palette de commandes (bureau)* |
| ![Diff dans la version terminal](docs/screenshots/tui-diff-fr.png)<br>*Diff dans la version terminal* | ![Thème Catppuccin dans la version terminal](docs/screenshots/tui-theme-fr.png)<br>*Thème Catppuccin Mocha (terminal)* |
| ![Discussion d'un agent et son rapport dans la colonne d'aperçu (terminal)](docs/screenshots/tui-agents-fr.png)<br>*Discussion d'agent et aperçu Markdown en direct (terminal)* | ![Discussion d'un agent (bureau)](docs/screenshots/gui-agents-fr.png)<br>*Discussion d'agent (bureau)* |
| ![Onglet Markdown et colonne d'aperçu (terminal)](docs/screenshots/tui-markdown-fr.png)<br>*Onglet Markdown et colonne d'aperçu (terminal)* | ![Palette de commandes (terminal)](docs/screenshots/tui-palette-fr.png)<br>*Palette de commandes (terminal)* |

</details>

## Démarrer

### Prérequis
- **Linux** (`x86_64` ou `aarch64`) et **`git`** à l'exécution
- **Version Rust (`sidetty-tui`) :** aucune dépendance supplémentaire pour les binaires précompilés (Rust **1.85+** et `cc` uniquement pour compiler depuis les sources)
- **Application de bureau (`sidetty`) :** Python **3.11+**, GTK **4.12+**, libadwaita **1.5+**, VTE pour GTK 4 (`Vte-3.91`), PyGObject et pycairo

### Installation

Les deux versions s'installent séparément : chaque release publie `sidetty-tui` (un binaire par architecture) et l'application de bureau (`sidetty-gtk-v*.tar.gz`) dans des fichiers distincts, tu ne télécharges que celle que tu utilises.

**Version Rust (`sidetty-tui`)** — binaires précompilés pour Linux `x86_64` et `aarch64` ([guide complet](docs/build-tui.fr.md) · [english](docs/build-tui.md)) :

```sh
# Installation en 1 ligne (télécharge la dernière release GitHub et vérifie l'empreinte SHA-256)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | sh

# Ou via npm / npx (sans installer Rust)
npx sidetty
# npm install -g sidetty   # ajoute la commande sidetty-tui

# Ou via Cargo (binaire précompilé avec cargo-binstall, ou compilé depuis les sources) / Nix
cargo binstall sidetty-tui
# cargo install sidetty-tui --locked
# nix run github:LambertMondo/sidetty
```

<details>
<summary><strong>Compiler depuis les sources ou télécharger depuis Releases</strong></summary>

Télécharge `sidetty-tui-v*-<arch>-linux.tar.gz` depuis les [Releases](https://github.com/LambertMondo/sidetty/releases), ou compile depuis les sources :
```sh
# Si le rustc de ta distribution est antérieur à 1.85 (Ubuntu 24.04 fournit 1.75) :
# curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y && . "$HOME/.cargo/env"

git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/tui
cargo build --release --locked
install -Dm755 target/release/sidetty-tui ~/.local/bin/sidetty-tui
sidetty-tui --version
```

</details>

**Application de bureau (`sidetty`)** — une petite archive pour toutes les architectures ; GTK 4, libadwaita et VTE viennent de ta distribution ([guide complet, Fedora & Arch](docs/build-gtk.fr.md) · [english](docs/build-gtk.md)) :

```sh
# Dépendances sur Ubuntu 24.04+ / Debian 13+
sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91 python3-pygments

# Installation en 1 ligne (télécharge seulement l'application de bureau depuis la dernière release GitHub et vérifie l'empreinte SHA-256)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh
# Désinstaller : curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh -s -- --uninstall
```

<details>
<summary><strong>Lancer l'application de bureau depuis un clone (contributeurs)</strong></summary>

```sh
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/gtk && ./install.sh   # la commande `sidetty` lance le clone : `git pull` la met à jour
```

</details>

## Utilisation et raccourcis

```sh
sidetty                                       # application de bureau : rouvre tes projets
sidetty .                                     # application de bureau : ajoute ou rouvre le dossier courant
sidetty-tui                                   # fenêtre borderless sur bureau (ferme le shell appelant) ; terminal en SSH
sidetty-tui --keep-terminal                   # fenêtre borderless en gardant le terminal appelant ouvert
sidetty-tui --tty                             # force le mode terminal classique dans le terminal courant
sidetty-tui ~/proj-a ~/proj-b                 # ouvre plusieurs projets d'un coup
sidetty-tui agent --name "Relecture" -- <cmd> # suit un outil en arrière-plan dans Agents (ou : sidetty agent)
```

| Action | Raccourci |
| :--- | :--- |
| **Palette de commandes** | `Ctrl+Espace` / `Alt+Maj+X` |
| **Diviser à droite / en bas** | `Alt+Maj+D` / `Alt+Maj+E` |
| **Nouvel onglet / fermer / plein écran** | `Alt+Maj+T` / `Alt+Maj+W` / `Alt+Maj+Z` |
| **Panneau voisin / onglet suivant · précédent** | `Alt+Maj+Flèches` / `Alt+Maj+N` · `P` |
| **Étiqueter liens, chemins et commits** | `Alt+Maj+U` (`Ctrl+clic` à la souris) |
| **Agents / Git / Fichiers / Barre latérale** | `Alt+Maj+A` / `G` / `F` / `B` |
| **Ouvrir un fichier / rechercher** | `Alt+Maj+L` / `Alt+Maj+M` |
| **Aide / quitter** | `Alt+Maj+H` / `Alt+Maj+Q` |

<details>
<summary><strong>Tous les raccourcis et actions souris</strong> (Terminal, panneau Git, aperçu Markdown)</summary>

#### Terminal : clavier et souris
| Action | Touches / Souris |
| :--- | :--- |
| Rechercher dans l'historique | `Alt+Maj+S` |
| Ouverture rapide (`:ligne`) / recherche dans le projet | `Alt+Maj+L` / `Alt+Maj+M` (`Entrée` / `Alt+Entrée` selon `path_links`, `Ctrl+R` regex) |
| Faire défiler l'historique | `Maj+PgPréc` / `Maj+PgSuiv` · `Maj+Début` / `Maj+Fin` · Molette |
| Saut de ligne dans Claude Code (pendant qu'il tourne) | `Maj+Entrée` (ou `Alt+Entrée`) |
| Agrandir / réduire le panneau Projets | Glisser le bord inférieur ou `Alt+Maj+J` / `Alt+Maj+K`. La hauteur est mémorisée. Pour la réinitialiser, choisir « Affichage : hauteur automatique du panneau Projets » dans la palette. |
| Projet suivant / précédent / ajouter un projet | `Alt+Maj+PgSuiv` / `Alt+Maj+PgPréc` / `Alt+Maj+O` |
| Message de commit / actualiser git | `Alt+Maj+C` / `Alt+Maj+R` |
| Sélectionner texte / mot / ligne / étendre (terminal, aperçu, diff, journal d'agent) | Glisser / Double-clic / Triple-clic / `Maj+clic` |
| Sélectionner dans un programme utilisant la souris (`vim`, `claude`) | `Maj+glisser` |
| Ouvrir une URL, un chemin (`:ligne:col`) ou un commit | `Ctrl+clic` (aperçu ou éditeur selon `path_links`) |
| Menu du terminal (dont *Ouvrir dans l'éditeur* sur un chemin) / coller la sélection | Clic droit (`Maj+clic droit` si souris captée) / Clic milieu |
| Renommer / réordonner un onglet | Double-clic / Glisser l'onglet |
| Menu du projet (nouveau terminal, ouvrir un fichier, rechercher, worktrees, retirer) | Clic droit sur un projet (`Espace` ou `Maj+F10` dans la liste) |
| Fenêtre borderless (`sidetty-tui`) : déplacer / maximiser / redimensionner | Glisser la zone vide des onglets ou la barre d'état · Double-clic barre d'onglets · Glisser les bords |
| Fenêtre borderless (`sidetty-tui`) : réduire / maximiser / menu de la fenêtre | `─` / `□` à droite de la barre d'onglets · Clic droit sur la zone vide des onglets ou la barre d'état |
| Fenêtre borderless (`sidetty-tui`) : plein écran / zoom / copier · coller | `F11` · `Ctrl++` / `Ctrl+-` / `Ctrl+0` (`Ctrl+à`) · `Ctrl+Maj+C` / `Ctrl+Maj+V` |

#### Panneau Git (`Alt+Maj+G`, `Échap` pour revenir au terminal)
| Touche | Action |
| :--- | :--- |
| `Tab` · `↑` `↓` · `Entrée` | Section suivante · se déplacer · ouvrir (projet, diff, fichier, commit) |
| `e` | Ouvrir le fichier ou le diff sélectionné dans l'éditeur (premier bloc modifié pour Git) |
| `-` | Replier ou déplier la carte active |
| `t` · `T` · `←` `→` | Changer d'onglet (Modifs / Fichiers / Markdown) · replier / déplier un dossier |
| `Espace` (ou `s`) · `u` · `a` · `A` | Indexer / retirer · retirer · tout indexer · tout retirer |
| `x` · `X` | Annuler les modifs du fichier · tout annuler (avec confirmation) |
| `c` · `m` · `g` | Message de commit · amend · message rédigé par Claude |
| `p` · `P` · `f` · `y` | Push · pull · fetch · synchroniser |
| `b` · `z` · `Z` | Branches · remiser (stash) · appliquer la remise |

#### Colonne d'aperçu (`Alt+Maj+→` depuis le terminal le plus à droite, ou clic)
| Touche | Action |
| :--- | :--- |
| `↑` `↓` · `j` `k` · `PgPréc` `PgSuiv` · `Espace` | Défiler d'une ligne / d'une page |
| `Début` · `Fin` · `g` `G` | Haut / bas (suit la fin quand le fichier grandit) |
| `e` | Ouvrir le fichier affiché dans l'éditeur (ligne visible ou ciblée pour du texte brut) |
| `Échap` · `q` · `Alt+Maj+←` | Fermer l'aperçu · revenir au terminal |

#### Onglet de diff (aussi avec les boutons au-dessus du diff)
| Touche | Action |
| :--- | :--- |
| `n` · `p` (ou `}` · `{`) | Bloc modifié suivant · précédent |
| `v` | Côte à côte ou une colonne (une colonne quand la place manque) |
| `e` | Ouvrir le fichier dans l'éditeur, au premier bloc modifié |

</details>

## Développement distant et SSH

Parce que **`sidetty-tui` tourne dans n'importe quel terminal avec ~10 Mo de RAM**, il fonctionne nativement en SSH — transformant un serveur Linux sans interface graphique ou une VM cloud en un véritable espace de travail agentique, sans installer de lourds démons IDE distants ni de tunnels de synchronisation de fichiers.

* **Déporter les calculs lourds :** exécute des agents de code (`claude`, `codex exec`, `agy`), des compilateurs et des suites de tests sur un serveur distant depuis un ordinateur léger ou une tablette.
* **Zéro surcharge serveur :** aucun serveur d'indexation en arrière-plan, aucun runtime Node.js ni binaire de plusieurs gigaoctets à déployer — uniquement le binaire autonome `sidetty-tui`.
* **Visibilité Agents & Git en direct :** observe l'arborescence des fichiers, les diffs et la colonne d'aperçu Markdown se mettre à jour en temps réel pendant que tes agents en arrière-plan (`sidetty-tui agent`) modifient les fichiers sur le serveur.
* **Éditeur et aperçus intégrés :** consulte les fichiers dans la colonne d'aperçu en lecture seule ou appuie sur `e` pour éditer directement sur le serveur avec `nano` ou Helix — sans montage `sshfs`.

```bash
# Se connecter au serveur dans tmux/screen pour que les agents survivent aux déconnexions
ssh user@your-server -t "tmux new -As sidetty"

# Lancer sidetty-tui dans ton dossier de projet
sidetty-tui ~/my-project
```

## Réglages

Facultatif : `~/.config/sidetty/config.toml` (partagé par les deux versions), ainsi que `SIDETTY_NO_SETUP` :

| Réglage / Variable | Version | Description | Défaut |
| :--- | :--- | :--- | :--- |
| `scrollback` | Les deux | Nombre de lignes d'historique du terminal | `10000` |
| `shell` | Les deux | Shell à lancer | Shell de connexion |
| `language` | Les deux | Langue de l'interface (`"auto"`, `"fr"`, `"en"`) | `"auto"` |
| `poll_interval` | Les deux | Secondes entre deux sondages git avec le focus (de `1` à `3600`) | `3` |
| `agents` | Les deux | Active le panneau Agents, le balayage et les variables d'env | `true` |
| `agents_retention_days` | Les deux | Jours de rétention des journaux d'agents terminés (min `1`) | `7` |
| `notifications` | Les deux | Alertes du projet actif (`"active"`), de tous les projets (`"all"`) ou aucune (`"off"`) | `"active"` |
| `restore_session` | Les deux | Restaure les onglets, divisions et dossiers au redémarrage | `true` |
| `commit_message_command` | Les deux | Commande (chaîne ou liste) recevant consigne + diff sur stdin | Claude Haiku / non défini |
| `editor` | Les deux | Commande d'éditeur (chaîne, liste ou modèle `{file}:{line}:{col}`) | `$VISUAL` › `$EDITOR` › Helix de sidetty › `nano` › `hx` |
| `editor_placement` | Les deux | Où ouvrir l'éditeur : `"split"` (division à droite) ou `"tab"` (nouvel onglet) | `"split"` |
| `editor_reuse` | Les deux | Réutilise l'éditeur déjà ouvert dans le projet au lieu d'ouvrir un panneau | `true` |
| `path_links` | Les deux | Action de `Ctrl+clic`, étiquettes, ouverture rapide et recherche : `"preview"` ou `"editor"` | `"preview"` |
| `syntax_highlight` | Les deux | Coloration syntaxique de l'aperçu (`false` = texte brut) | `true` |
| `helix_download` | Les deux | Télécharger le Helix officiel quand aucun éditeur n'est trouvé (`false` = ouvrir un terminal avec la commande d'installation du système) | `true` |
| `diff_side_by_side` | Les deux | Afficher les diffs côte à côte (avant \| après) quand la place le permet (`false` = une colonne) | `true` |
| `[[commands]]` | Les deux | Commandes personnalisées dans la palette (`name`, `run`, `placement` facultatif : `"tab"` ou `"split"`) | Aucune |
| `worktree_prefill` | Les deux | Commande préremplie sans Entrée dans le premier terminal d'un worktree créé (ex. `"claude"`) | Non défini |
| `check_updates` | Les deux | Chercher une nouvelle version sur GitHub une fois par jour et l'annoncer dans un coin (`false` = jamais) | `true` |
| `nested_launch` | Les deux | `sidetty-tui` lancé depuis un terminal de sidetty : `"ask"` (demander), `"here"` (le lancer dans ce terminal) ou `"window"` (ouvrir sa propre fenêtre) | `"ask"` |
| `font` | Les deux | Police à chasse fixe (ex. `"JetBrains Mono 12"` ; utilisée par GTK et la fenêtre borderless) | Police système |
| `theme` | Bureau | Thème de fenêtre : `"system"`, `"dark"` ou `"light"` | `"system"` |
| `SIDETTY_NO_SETUP` | Les deux (env) | Toute valeur non vide saute l'assistant de premier lancement | Non définie |

<details>
<summary><strong>Exemple de <code>~/.config/sidetty/config.toml</code></strong></summary>

```toml
font = "JetBrains Mono 12"     # bureau et fenêtre borderless sidetty-tui
scrollback = 10000             # les deux versions
shell = "/usr/bin/zsh"         # les deux versions
theme = "system"               # application de bureau seulement : "system", "dark" ou "light"
language = "auto"              # les deux versions : "auto" (système), "fr" ou "en"
poll_interval = 3              # les deux versions (de 1 à 3600)
agents = true                  # les deux versions
agents_retention_days = 7      # les deux versions (min : 1)
notifications = "active"       # les deux versions : "active", "all" ou "off"
restore_session = true         # les deux versions
# commit_message_command = "codex exec -"
# commit_message_command = ["codex", "exec", "-"]
# editor = "nano"                # les deux versions : chaîne, liste ou modèle avec {file}/{line}/{col}
editor_placement = "split"     # les deux versions : "split" ou "tab"
editor_reuse = true            # les deux versions
path_links = "preview"         # les deux versions : "preview" ou "editor"
syntax_highlight = true        # les deux versions
helix_download = true          # les deux versions
diff_side_by_side = true       # les deux versions
# worktree_prefill = "claude"  # les deux versions : prérempli sans Entrée dans un nouveau worktree
check_updates = true           # les deux versions
nested_launch = "ask"          # les deux versions : "ask", "here" ou "window"

# [[commands]]
# name = "Docker"
# run = "lazydocker"
#
# [[commands]]
# name = "Tests en continu"
# run = "bacon test"
# placement = "split"          # "tab" (défaut) ou "split"
```

</details>

## À savoir

<details>
<summary><strong>Éditeur, recherche, worktrees, branches, notifications, aperçu et plus</strong> (13 points)</summary>

- **Éditeur (nano par défaut, Helix en option) :** par défaut, sidetty utilise `editor`, `$VISUAL`, `$EDITOR`, puis un Helix déjà téléchargé par sidetty (ou dans le `PATH` à côté), puis `nano` (préinstallé sur presque tous les systèmes Linux), puis Helix (`hx`/`helix`). Quand `nano` est lancé sans options ni `~/.nanorc` personnel, sidetty ajoute `-l -m -i` (numéros de ligne, souris, indentation auto) tout en conservant la coloration syntaxique de `/etc/nanorc`, ajoute `-F` (`--multibuffer`) quand `editor_reuse = true` pour ouvrir les fichiers suivants dans le même panneau `nano` (un `nano` lancé sans `-F` n'est jamais réutilisé : son `Ctrl+R` insérerait le fichier dans le texte en cours), et affiche un court rappel des commandes essentielles à l'ouverture d'un éditeur (`nano`, `hx`, `vim`/`nvim`, `micro`, `emacs`, `kak`). L'ouverture transmet `+ligne` à nano/Vim/Neovim/Kakoune/micro/Emacs et `fichier:ligne:col` à Helix (ou ton modèle `{file}:{line}:{col}`) dans un shell neuf, et réutilise l'éditeur déjà ouvert dans le projet quand `editor_reuse = true`. Tant que Helix (`hx`/`helix`) est au premier plan, `Alt+Maj+U` et `Alt+Maj+C` lui sont laissés (les étiquettes et le message de commit restent accessibles via la palette, `Ctrl+clic` ou `c` dans le panneau Git). Si tu choisis Helix dans l'assistant de configuration (ou dans la palette : `Éditeur : installer Helix…`), ou si aucun éditeur n'est trouvé, sidetty télécharge la version officielle de Helix (17 Mo environ, empreinte vérifiée) dans `~/.local/share/sidetty/helix`, sans `sudo`, puis ouvre le fichier ; une fenêtre montre la progression (`Masquer` laisse le téléchargement continuer, `Annuler` l'arrête). Ce Helix prend un thème qui suit celui de sidetty, clair ou sombre, avec les mêmes couleurs que l'aperçu ([`themes/helix.toml`](themes/helix.toml)) ; crée `~/.config/helix/config.toml` pour utiliser tes propres réglages de Helix. Avec `helix_download = false`, un terminal s'ouvre à la place avec la commande d'installation de ta distribution déjà tapée. Un Helix dans ton `PATH`, `$VISUAL`, `$EDITOR` ou `editor` passe toujours en premier.
- **Recherche dans le projet (`rg`) :** la recherche dans le contenu (`Alt+Maj+M`) utilise [`ripgrep`](https://github.com/BurntSushi/ripgrep) (`rg`) s'il est dans le `PATH`, sinon `git grep` dans les dépôts Git. Hors d'un dépôt Git, installe `rg` pour chercher dans les fichiers.
- **Worktrees :** un worktree est une deuxième copie du projet sur une autre branche, pour travailler (ou lancer un agent) sans toucher à tes fichiers en cours. Chaque worktree Git s'ouvre comme un projet sidetty, indenté avec `⎇` sous son dépôt principal s'il est ouvert. Crée, ouvre ou supprime un worktree par un clic droit sur le projet, depuis la palette (`Projet : nouveau / ouvrir / supprimer le worktree…`) ou avec `Ctrl+W` dans la fenêtre des branches (`Entrée` sur une branche active ailleurs ouvre son worktree). Le dossier par défaut suit `<dépôt>.<branche>`, la suppression passe par `git worktree remove` sans `--force` et conserve la branche. Les worktrees créés hors de sidetty (par un agent ou en ligne de commande) apparaissent d'eux-mêmes sous leur dépôt, et ceux qui ont disparu sont retirés ; à partir de deux, ils se replient sous une ligne `worktrees (n)` (clic, `Entrée`, `→`/`←`). Un worktree retiré de la liste à la main reste masqué jusqu'à ce que tu le rouvres.
- **Branches :** à partir de deux branches locales, un dépôt les liste aussi sous une ligne `branches (n)` (les plus récentes d'abord ; clic, `Entrée`, `→`/`←`) : `✓` marque la branche du dossier du dépôt, `⎇` une branche ouverte dans un worktree. Un clic sur une branche, ou `Entrée`, ne bascule jamais le dossier : il ouvre le dépôt pour sa propre branche, le worktree qui a la branche, ou sinon un nouveau worktree (`<dépôt>.<branche>`, fenêtre de création préremplie). Son menu du clic droit (au clavier : `Maj+F10` dans l'application de bureau, `Espace` ou `F10` dans la version terminal) permet aussi de basculer le dossier du dépôt sur la branche. Si un programme tourne dans un de ses terminaux (un agent, un éditeur, une commande), y compris ceux d'un projet ouvert dans un de ses sous-dossiers, ou si le panneau Agents y a un agent au travail, sidetty demande d'abord et propose un worktree à la place : la bascule remplacerait les fichiers sous lui, et ses prochains commits iraient sur l'autre branche. La liste des branches de la carte Git pose la même question, aussi avant de créer une branche. Les noms de branche arrivent à git après `--` : une branche nommée comme une option (`--orphan`, que `git update-ref` permet) n'est jamais lue comme telle ; poussées et fusions nomment la branche en entier (`refs/heads/…`) : une branche qui a le nom d'une étiquette, ou qui commence par `+`, n'est jamais prise pour l'étiquette ni pour une poussée forcée. Les caractères de contrôle ou de sens de lecture d'un nom s'affichent `�`, dans les listes comme dans les fenêtres de confirmation.
- **Onglet Markdown :** les fichiers Markdown sont groupés par dossier (la racine du projet d'abord). Clique sur un dossier, ou utilise `→` et `←`, pour l'ouvrir ou le fermer ; une pastille verte signale un fichier modifié ces dernières minutes, même dans un dossier fermé. Les dossiers et fichiers cachés (dont le nom commence par un point, comme `.github/` ou les skills et agents des outils d'IA dans `.agents/` et `.claude/`) n'y figurent pas, pour ne pas noyer les documents du projet ; ouvre-les depuis l'onglet Fichiers ou l'ouverture rapide.
- **Nouvelles versions :** une fois par jour au plus, sidetty demande à GitHub la dernière version publiée (une requête, hors du fil de l'interface ; le résultat est gardé dans `~/.config/sidetty/update-check.json`). Quand une version plus récente existe, une petite bulle en bas à droite propose `Installer`, `Nouveautés` et `Ignorer cette version` ; `×` la cache jusqu'au prochain lancement, et les mêmes actions restent dans la palette (`Mise à jour : …`). `Installer` ouvre un onglet de terminal avec la bonne commande déjà tapée, sans Entrée : l'installeur en une ligne, `npm install -g sidetty` ou `cargo binstall`/`cargo install` pour `sidetty-tui` selon la façon dont il a été installé ; pour l'application de bureau, son installeur (`install-gtk.sh`) si elle vient d'une release, `git pull` puis `gtk/install.sh` si elle tourne depuis un clone. Nix et les builds locaux n'ont que les notes de version. `check_updates = false` coupe la vérification.
- **sidetty dans sidetty :** lancer `sidetty-tui` depuis un terminal de sidetty, sur un bureau, n'ouvre plus une nouvelle fenêtre sans prévenir. Le sidetty en cours demande s'il faut le lancer dans ce terminal ou dans une nouvelle fenêtre, avec une case `Mémoriser ce choix` ; le choix est enregistré dans `config.toml` sous `nested_launch`, et la commande de palette `Réglages : sidetty dans sidetty, redemander à chaque fois` l'oublie. `--window` et `--tty` sautent la question, et sans bureau il se lance dans le terminal comme avant. L'application de bureau ne peut s'ouvrir que dans une fenêtre : elle ne pose pas la question.
- **Notifications :** par défaut, seul le projet actif t'alerte. Quand la fenêtre est en arrière-plan, sidetty signale la fin d'une commande de 10 secondes ou plus et les demandes d'attention du terminal. Les sonneries rapprochées sont regroupées pendant 10 secondes. Un clic ouvre le projet si le bureau prend en charge cette action. Dans la fenêtre active, les alertes restent internes. Les pastilles restent visibles même avec `notifications = "off"`. Une pause dans la sortie ne déclenche aucune alerte. La version terminal utilise `notify-send` sur le bureau local et la sonnerie du terminal en SSH.
- **Agents et protocole :** spécification complète du lanceur et du protocole fichiers dans [docs/agents.fr.md](docs/agents.fr.md) ([english](docs/agents.md)).
- **Aperçu :** Markdown CommonMark/GFM en lecture seule (tables, dont le texte des cellules passe à la ligne pour tenir dans la largeur, cases à cocher, texte barré, métadonnées YAML) et code coloré (moteur de bat dans la version terminal, Pygments dans l'application de bureau, couleurs de ton thème ; `syntax_highlight = false` la coupe). Le bouton `✎ éditeur (e)` ouvre le fichier dans ton éditeur, à la place de l'aperçu : quand tu quittes l'éditeur, l'aperçu revient, rechargé. Les fichiers de plus de 2 Mio et les binaires ne sont pas affichés.
- **Fenêtre native borderless (`sidetty-tui`) :** sur un bureau Linux local (Wayland ou X11, hors SSH), `sidetty-tui` ouvre par défaut sa propre fenêtre native sans barre de titre qui dessine directement la grille `ratatui` (bordures Box Drawing, blocs et Braille tracés au pixel près, police système ou `font` de `config.toml`, presse-papiers Wayland natif). Lancé depuis un shell interactif autonome, il se détache (`setsid`) et ferme ce shell dès que la fenêtre est affichée (sans toucher au terminal si tu es dans `tmux`, un IDE, SSH, Sidetty, ou si d'autres tâches tournent ; passe `--keep-terminal` pour le garder ouvert, `--tty` pour rester dans le terminal courant, ou `--no-default-features` à la compilation pour un binaire 100 % terminal sans dépendances fenêtre).
- **Terminaux hôtes (`--tty`) :** certains terminaux gardent `Maj+PgPréc/PgSuiv` pour eux (utilise la molette ou la recherche `Alt+Maj+S`) ; `Maj+Entrée` dans les panneaux TUI demande le protocole clavier de kitty (sinon `Alt+Entrée`). En mode fenêtre native, les touches étendues sont toujours actives. Dans la version terminal, un programme qui active le protocole clavier de kitty dans un panneau (Helix, par exemple) l'obtient : `Échap`, `Maj+Entrée` et les touches avec `Ctrl`/`Alt` lui arrivent sans ambiguïté ; les touches que le terminal hôte ne sait envoyer qu'à l'ancienne (`Ctrl+\`, `Ctrl+]`, `Ctrl+^`, `Ctrl+_`) passent telles quelles.
- **Identifiants Git :** push et pull utilisent ton agent SSH ou ton gestionnaire d'identifiants git existant - sidetty ne demande jamais de mot de passe.

</details>

## Contribuer

Les contributions sont les bienvenues - notamment les portages macOS/Windows de la version terminal, de nouvelles traductions et des paquets de distribution. Consulte [CONTRIBUTING.md](CONTRIBUTING.md#contribuer-à-sidetty) avant d'ouvrir une Pull Request.

<details>
<summary><strong>Organisation du dépôt</strong></summary>

```text
gtk/            application de bureau (Python, GTK 4, libadwaita, VTE)
tui/            version Rust (fenêtre native borderless + terminal TUI : ratatui, alacritty_terminal, winit)
npm/            paquet npm/npx et scripts d'empaquetage binaire
themes/         thèmes de couleurs partagés par les deux
i18n/           traductions partagées par les deux
tests/          données de test partagées (agents, Markdown, config.toml, liens, éditeur, fuzzy, recherche, worktrees, branches, menu de projet)
docs/           guides de compilation, protocole des agents, captures, logo
install.sh      installateur en 1 ligne de sidetty-tui (x86_64 et aarch64)
install-gtk.sh  installateur en 1 ligne de l'application de bureau
flake.nix       Flake Nix pour sidetty-tui
```

</details>

## Remerciements

sidetty s'appuie sur ces projets. Merci à leurs auteurs.

| Projet | Sert à | Licence |
| :--- | :--- | :--- |
| [Helix](https://helix-editor.com) | Éditeur modal facultatif, téléchargé à la demande (version officielle) | MPL-2.0 |
| [bat](https://github.com/sharkdp/bat), via [syntect](https://github.com/trishume/syntect) et [two-face](https://github.com/CosmicHorrorDev/two-face) | Coloration de l'aperçu (version terminal) : moteur, langages et thème `ansi` de bat ([licences des définitions de langages](https://github.com/CosmicHorrorDev/two-face/blob/main/generated/acknowledgements_full.md)) | MIT / Apache-2.0 |
| [Pygments](https://pygments.org) | Coloration de l'aperçu (application de bureau) | BSD-2-Clause |
| [ripgrep](https://github.com/BurntSushi/ripgrep) | Recherche dans le projet, s'il est installé | Unlicense / MIT |
| [ratatui](https://ratatui.rs) et [alacritty_terminal](https://github.com/alacritty/alacritty) | Interface et terminaux de `sidetty-tui` | MIT / Apache-2.0 |
| [winit](https://github.com/rust-windowing/winit), [softbuffer](https://github.com/rust-windowing/softbuffer), [cosmic-text](https://github.com/pop-os/cosmic-text) et [smithay-clipboard](https://github.com/Smithay/smithay-clipboard) | Fenêtre native borderless, rendu texte et presse-papiers Wayland de `sidetty-tui` | MIT / Apache-2.0 |
| [GTK](https://gtk.org), [libadwaita](https://gnome.pages.gitlab.gnome.org/libadwaita/) et [VTE](https://gitlab.gnome.org/GNOME/vte) | Interface et terminaux de l'application de bureau | LGPL |
| [pulldown-cmark](https://github.com/pulldown-cmark/pulldown-cmark) | Aperçu Markdown | MIT |

## Licence

Distribué sous licence MIT. Voir [LICENSE](LICENSE) pour plus d'informations.
