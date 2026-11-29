<p align="center">
  <img src="docs/logo-banner.png" alt="sidetty" width="547">
</p>

<p align="center"><b>Le terminal au centre. Git à côté.</b></p>

<p align="center">
  <a href="LICENSE"><img alt="Licence : MIT" src="https://img.shields.io/badge/licence-MIT-8b5cf6"></a>
  <img alt="Plateforme : Linux" src="https://img.shields.io/badge/plateforme-Linux-f97316">
  <a href="README.md"><img alt="English" src="https://img.shields.io/badge/read_in-English-555"></a>
</p>

---

**sidetty** (*side* + *tty*, « à côté du terminal ») est un espace de travail léger
pour celles et ceux qui vivent dans le terminal : de vrais terminaux à droite, tes
projets et leur **arbre git** à gauche, comme le panneau « contrôle de source » de
VS Code ou de Cursor, sans charger d'IDE.

Il existe en deux versions qui ont les mêmes fonctions :

| | **sidetty** (application de bureau) | **sidetty-tui** (100 % terminal) |
|---|---|---|
| Fonctionne | dans sa propre fenêtre | dans le terminal que tu utilises déjà |
| Écrit en | Python, GTK 4, libadwaita, VTE | Rust, ratatui, alacritty_terminal |
| Mémoire | ~145 Mo | **~10 Mo** |
| Plateforme | Linux | Linux |

![sidetty, application de bureau](docs/screenshots/gui-dark.png)

![sidetty-tui, dans un terminal](docs/screenshots/tui-overview.png)

## Philosophie

- **Le travail se fait dans le terminal.** Les agents de code comme Claude Code ou
  Codex, les tests, les serveurs : tout tourne dans un shell. Le terminal doit être
  au centre de l'écran, pas une bande en bas d'un éditeur.
- **Il faut quand même voir ce qui change.** Quels fichiers ont bougé, à quoi
  ressemble le diff, sur quelle branche on est, ce qui a été fusionné : un panneau
  git répond d'un coup d'œil et permet de faire le commit sans lâcher le clavier.
- **Rien d'autre.** Pas d'éditeur, pas d'indexation, pas d'extensions, pas de
  télémétrie. Ouvrir un IDE juste pour avoir « un terminal et l'arbre git » peut
  coûter des gigaoctets de RAM ; la version terminal de sidetty en prend environ 10 Mo.
- **Tes outils, ton terminal.** sidetty utilise ton shell, ton invite et, dans la
  version terminal, les couleurs et la police de ton terminal. Il ne remplace pas
  ton éditeur.

## Ce que tu peux faire aujourd'hui

- **Lancer tes agents et voir ce qu'ils changent.** Claude Code, Codex ou
  n'importe quel outil dans de vrais terminaux à droite ; l'arbre git, les diffs
  et le graphe des commits à gauche, actualisés tout seuls.
- **Regarder les agents travailler.** Les sous-agents de Claude Code et les
  outils lancés en arrière-plan apparaissent dans un panneau Agents en direct ;
  ouvre-en un pour suivre sa consigne, ses appels d'outils et ses réponses comme
  une conversation, et arrête-le au besoin.
- **Suivre les fichiers qu'ils écrivent.** Une colonne d'aperçu affiche le
  Markdown ou le texte et se recharge quand le fichier change : lis un plan ou un
  compte rendu pendant qu'il s'écrit.
- **Ne plus perdre de vue les tâches longues.** Chaque onglet indique si son
  shell est au repos, occupé ou en train d'écrire ; une commande d'au moins 10 s
  qui se termine hors de vue laisse une **✓** sur son onglet, un message, et une
  sonnerie ou une notification de bureau.
- **Passer de la sortie au code.** Ctrl+clic sur un chemin comme `src/app.rs:42`
  l'ouvre à cette ligne à côté des terminaux (ou son diff s'il a changé), sur un
  identifiant de commit pour voir le commit ; **Alt+Maj+U** étiquette chaque lien,
  chemin et commit à l'écran pour en ouvrir ou copier un en deux touches.
- **Lire et réutiliser la sortie des terminaux.** Ctrl+clic sur les liens,
  sélection d'un mot ou d'une ligne, menu au clic droit, défilement de
  l'historique au clavier et recherche dans l'historique.
- **Organiser ton espace et le retrouver.** Onglets, divisions, onglets renommés,
  panneaux déplacés et redimensionnés au clavier ; tout revient, projet par
  projet, au lancement suivant, avec `claude --continue` qui attend là où Claude
  Code tournait.
- **Faire tes commits sans lâcher le clavier.** Indexer, annuler, valider,
  corriger le dernier commit, push, pull, branches, stash ; Claude Code peut même
  rédiger le message de commit.
- **Les mêmes fonctions en deux versions.** Une application de bureau GTK et une
  version 100 % terminal d'environ 10 Mo, avec la même palette, les mêmes
  raccourcis Alt+Maj et les mêmes thèmes.

## Fonctions

**Terminaux**

*Onglets et panneaux*
- Des onglets, et des divisions à droite ou en bas autant de fois que tu veux, en
  parts égales. Fais glisser un séparateur pour redimensionner, ou redimensionne
  au clavier (palette → **Terminal : redimensionner le panneau (flèches)**).
- Plein écran d'un panneau et retour (Alt+Maj+Z). Passe d'un panneau à l'autre
  avec Alt+Maj+flèches, ou échange deux panneaux (palette → **Terminal : déplacer
  le panneau (flèches)**).
- Renomme un onglet d'un double-clic (ou depuis la palette) ; réordonne les
  onglets en les faisant glisser (ou depuis la palette).
- **Ta disposition revient** : onglets, divisions, noms des onglets et dossier de
  chaque panneau sont restaurés, projet par projet, au lancement suivant, avec
  `claude --continue` prérempli (sans être lancé) là où Claude Code tournait.
  `restore_session = false` désactive cette restauration.

*Savoir ce qui se passe*
- Chaque onglet indique ce qui se passe : **○ dossier** quand le shell est au
  repos, **● programme** quand quelque chose tourne (avec le titre qu'il affiche,
  par exemple Claude Code), et un indicateur qui tourne quand il produit de la
  sortie. Une **×** ferme l'onglet.
- Une commande d'au moins 10 s qui se termine hors de vue (autre onglet ou
  projet, derrière un panneau en plein écran, fenêtre sans focus) laisse une
  **✓** sur son onglet et un message avec sa durée (« cargo terminé (2 min
  13 s) »), plus une sonnerie (version terminal) ou une notification de bureau
  (application de bureau) quand la fenêtre n'a pas le focus.

*Lire, sélectionner, chercher*
- Les programmes qui utilisent la souris (Claude Code, vim, htop…) la reçoivent ;
  garde **Maj** enfoncée pour sélectionner quand même. Ailleurs, glisser
  sélectionne, le **double-clic** prend un mot, le **triple-clic** une ligne, et
  **Maj+clic** étend la sélection.
- **Ctrl+clic** ouvre les liens (URL et liens OSC 8), soulignés au survol. Le
  **clic droit** ouvre le menu du terminal (copier, coller, tout sélectionner,
  ouvrir ou copier le lien, diviser, fermer) ; le **clic milieu** colle la
  dernière sélection.
- Fais défiler l'historique à la molette, avec **Maj+PgPréc/PgSuiv** et
  **Maj+Début/Fin** ; une étiquette cliquable **↑ n lignes** signale que tu es
  remonté et te ramène en bas.
- **Ctrl+clic sur un chemin de fichier** (`src/app.rs`, `./tui/main.rs:12:5`,
  `a/src/x.rs` dans un diff…) l'ouvre dans la colonne d'aperçu à cette ligne,
  surlignée ; sans ligne, un fichier modifié s'ouvre sur son diff. **Ctrl+clic sur
  un identifiant de commit** ouvre le commit. Seuls les fichiers du projet
  comptent.
- **Alt+Maj+U** pose une courte étiquette sur chaque lien, chemin et commit à
  l'écran : tape-la pour ouvrir, avec **Maj** pour copier ; **Échap** annule.
- **Alt+Maj+S** cherche dans l'historique : texte simple, casse intelligente,
  **Entrée** ou **↑** pour les occurrences plus anciennes, **↓** pour les plus
  récentes, **Échap** pour fermer.

*Saisie*
- **Maj+Entrée** insère un saut de ligne dans Claude Code et les outils
  semblables pendant qu'ils tournent (au prompt du shell, c'est une Entrée
  normale). Dans la version terminal, il faut un terminal hôte compatible avec le
  protocole clavier de kitty (kitty, foot, WezTerm, Ghostty, Alacritty…) ; sinon,
  utilise **Alt+Entrée**.
- Les programmes qui demandent les événements de focus (vim, neovim) savent quand
  leur panneau gagne ou perd le clavier, et le curseur prend la forme qu'ils
  demandent.

**Projets**
- Une liste de dossiers en haut de la barre latérale. Chaque projet garde ses
  propres terminaux, qui continuent de tourner quand tu passes à un autre projet.
- Pour chaque projet : la branche, le nombre de fichiers modifiés, un badge `⚙ N`
  quand un projet non actif a des agents IA en cours, et une pastille d'activité.
  Bleue clignotante : un terminal écrit (ton agent travaille). Verte : nouvelle
  sortie non vue. Orange : un terminal a sonné.

**Agents**
- Un carré **Agents** apparaît entre Projets et Git dès que des agents IA
  travaillent pour le projet actif, et reste visible 30 s après la fin du dernier.
- Les **sous-agents de Claude Code** sont détectés automatiquement sans réglage.
  Tout autre outil en arrière-plan (`agy`, `codex exec`, `claude -p`…) peut
  s'enregistrer avec le lanceur intégré (`$SIDETTY_AGENT_CMD --name "…" -- <cmd>`)
  ou via le protocole fichiers.
- Un clic sur un agent le montre au travail comme dans une discussion, dans un
  onglet `◆ <nom>` : sa consigne (repliée, **e** pour la déplier), ses
  réflexions, chaque appel d'outil sur une ligne avec les listes de tâches et
  des résultats écourtés (**c** pour le mode compact qui masque les résultats
  d'outils, **n** / **N** pour sauter entre consignes, réponses et erreurs), et
  ses réponses rendues en Markdown. Un agent générique en cours peut être arrêté
  depuis l'onglet (**x** ou bouton d'arrêt) ou la palette (avec confirmation).
  Le format du journal est reconnu tout seul (sous-agents Claude Code,
  `claude -p` et `agy` en mode stream-json, texte brut). **Alt+Maj+A** va au
  carré des agents (ou ouvre l'historique du projet), et la palette permet de
  copier ou d'ajouter les instructions pour les IA.
- Spécification complète : [docs/agents.fr.md](docs/agents.fr.md).

**Git** (le panneau « contrôle de source »)
- Branche courante et sélecteur de branches : recherche, création, branches
  distantes, badge « fusionnée », fusion, suppression.
- Synchronisation avec compteurs ↓↑ : pull puis push, « Publier » pour une
  nouvelle branche, et aussi fetch, pull et push séparément.
- Message de commit et bouton **Commit**. Si rien n'est indexé, toutes les
  modifications sont incluses. Aussi « Commit et push » et « Modifier le dernier
  commit ».
- Facultatif : faire rédiger le message par **Claude Code** (`claude -p`, modèle
  Haiku, dans le style de tes derniers commits). N'importe quelle autre commande
  peut être configurée.
- Modifications rangées en indexées, non indexées et conflits. Indexer, retirer
  ou annuler fichier par fichier ou tout d'un coup.
- Un clic sur un fichier ouvre son **diff** dans un onglet, avec numéros de ligne.
- **Graphe des commits** avec couloirs, fusions, badges de branches et
  d'étiquettes, pour toutes les branches ou la branche courante. Un clic sur un
  commit l'affiche.
- Fusion ou rebase en cours : continuer ou abandonner depuis le panneau. Remise
  (stash) et application de la remise.
- Rafraîchissement automatique : surveillance de `.git`, activité des terminaux et
  sondage léger. Git ne tourne jamais dans le fil de l'interface, qui ne gèle pas.

**Fichiers et aperçu Markdown**
- Trois onglets sur la carte Git : **Modifications**, **Fichiers** (arborescence
  du projet chargée à la demande, avec les fichiers ignorés par git en grisé et
  les lettres d'état git) et **Markdown** (liste à plat des documents Markdown du
  projet, les plus récemment modifiés en premier, avec une pastille verte pour
  les fichiers modifiés depuis moins de 5 min — pratique pour suivre les fichiers
  écrits par les agents).
- Un clic (ou Entrée) sur un fichier ouvre une **colonne d'aperçu** à droite des
  terminaux (rendu Markdown CommonMark/GFM ou texte brut), qui se recharge toute
  seule dès que le fichier change sur le disque en gardant ta position de
  défilement, et qui suit la fin si tu y étais déjà : tu vois un agent écrire
  son plan ou son rapport en direct. Un fichier supprimé est marqué
  « (supprimé) » et son dernier contenu reste affiché.
- Chaque projet garde son fichier ouvert. La colonne se redimensionne à la
  souris (sa largeur est mémorisée) ; dans un terminal étroit, elle occupe toute
  la zone principale. **Alt+Maj+F** ouvre l'arborescence, **Alt+Maj+→ / ←**
  passe des terminaux à l'aperçu et inversement, **Échap** ou **q** le ferme.

**Partout**
- **Assistant de premier lancement** : au premier démarrage, un court assistant
  en 4 étapes (en anglais par défaut) permet de choisir la langue de
  l'interface, d'essayer les thèmes de couleurs en direct, de régler le carré
  **Agents** et les instructions pour les outils, et de revoir les raccourcis
  essentiels. Relançable à tout moment depuis la palette de commandes
  (**Réglages : assistant de configuration…**) ou, dans l'application de bureau,
  depuis le menu principal.
- **Palette de commandes** (Ctrl+Espace) : toutes les actions, avec recherche et
  raccourci affiché.
- **Rail fin et cartes repliables** : replie la barre latérale en un rail fin
  (**Alt+Maj+B**, ou `«` dans la version terminal) qui garde les initiales et
  pastilles des projets, les agents actifs et le compteur git, et replie chaque
  carte (Projets, Agents, Git, Graphe) sur sa ligne de titre par un clic sur le
  titre ou avec **-** (en version terminal).
- **Mêmes raccourcis dans les deux versions** : Alt+Maj+lettre.
- **Thèmes**, partagés par les deux versions : Adwaita sombre et clair, Catppuccin
  Mocha, Dracula, Gruvbox, Nord, Solarized sombre et clair, Tokyo Night, ou les
  couleurs du système ou du terminal.
- Le logo sidetty occupe les espaces vides : un terminal neuf, un graphe vide, une
  copie de travail propre.

| | |
|---|---|
| ![Diff et thème clair](docs/screenshots/gui-light-diff.png) | ![Palette de commandes](docs/screenshots/gui-palette.png) |
| ![Diff dans la version terminal](docs/screenshots/tui-diff.png) | ![Thème Catppuccin](docs/screenshots/tui-theme.png) |

## Installation

sidetty fonctionne sous **Linux**. Les guides couvrent Ubuntu/Debian, Fedora et Arch :

- **Application de bureau** : [docs/build-gtk.fr.md](docs/build-gtk.fr.md). Sur Ubuntu 24.04+ / Debian 13+ :

  ```sh
  sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91
  git clone https://github.com/LambertMondo/sidetty.git
  cd sidetty/gtk && ./install.sh      # puis : sidetty [dossier…]
  ```

- **Version terminal** : [docs/build-tui.fr.md](docs/build-tui.fr.md). Télécharge le
  binaire dans les [releases](https://github.com/LambertMondo/sidetty/releases), ou
  compile-le avec Rust 1.85+ (plus `git` et un éditeur de liens C `cc`) :

  ```sh
  git clone https://github.com/LambertMondo/sidetty.git
  cd sidetty/tui && cargo build --release --locked
  install -Dm755 target/release/sidetty-tui ~/.local/bin/sidetty-tui
  sidetty-tui --version
  ```

## Utilisation

```sh
sidetty                 # application de bureau : rouvre tes projets
sidetty .               # ajoute (ou rouvre) le dossier courant
sidetty-tui             # version terminal : le dossier courant devient le projet actif
sidetty-tui ~/a ~/b     # plusieurs projets d'un coup
sidetty agent --name "Relecture" -- <cmd>    # lance un agent suivi (ou sidetty-tui agent)
```

### Raccourcis (les deux versions)

| Action | Touches |
|---|---|
| Palette de commandes | **Ctrl+Espace** |
| Diviser à droite / en bas | **Alt+Maj+D** / **Alt+Maj+E** |
| Nouvel onglet / fermer le panneau | Alt+Maj+T / Alt+Maj+W |
| Plein écran du panneau (bascule) | Alt+Maj+Z |
| Panneau voisin | Alt+Maj+← ↑ ↓ → |
| Onglet suivant / précédent | Alt+Maj+N / Alt+Maj+P |
| Rechercher dans l'historique du terminal | Alt+Maj+S |
| Étiqueter liens, chemins et commits (taper pour ouvrir, Maj pour copier) | Alt+Maj+U |
| Faire défiler l'historique du terminal | Maj+PgPréc / Maj+PgSuiv · Maj+Début / Maj+Fin |
| Saut de ligne dans Claude Code (pendant qu'il tourne) | Maj+Entrée (ou Alt+Entrée) |
| Projet suivant / précédent | Alt+Maj+PgSuiv / Alt+Maj+PgPréc |
| Ajouter un projet | Alt+Maj+O |
| Carré des agents (ou historique) | Alt+Maj+A |
| Panneau git / message de commit | Alt+Maj+G / Alt+Maj+C |
| Fichiers du projet (arborescence) | Alt+Maj+F |
| Barre latérale (dépliée / rail fin) / actualiser git | Alt+Maj+B / Alt+Maj+R |
| Aide / quitter | Alt+Maj+H / Alt+Maj+Q |

L'application de bureau accepte aussi Ctrl+Maj+T, W, D, E, Z, O, B, G et R. Dans
la version terminal, Ctrl+Maj appartient à ton terminal (nouvel onglet, copier,
coller…) : sidetty s'en tient donc à Alt+Maj, que les terminaux laissent libre.
Les combinaisons Ctrl+lettre vont toujours à tes programmes (Ctrl+B, Ctrl+R… pour
Claude Code, readline ou tmux).

### Souris dans un terminal (les deux versions)

| Action | Souris |
|---|---|
| Sélectionner | glisser (copié aussitôt dans la version terminal ; Ctrl+Maj+C dans l'application de bureau) |
| Sélectionner un mot / une ligne | double-clic / triple-clic |
| Étendre la sélection | Maj+clic |
| Sélectionner dans un programme qui utilise la souris | Maj+glisser |
| Ouvrir un lien | Ctrl+clic |
| Ouvrir un fichier à sa ligne / un commit | Ctrl+clic sur un chemin / un identifiant de commit |
| Menu du terminal | clic droit (dans la version terminal, Maj+clic droit dans les programmes qui utilisent la souris) |
| Coller la dernière sélection | clic milieu |
| Revenir en bas de l'historique | clic sur l'étiquette **↑ n lignes** |
| Renommer / réordonner un onglet | double-clic / glisser l'onglet |

Dans le panneau git (Alt+Maj+G, Échap pour revenir au terminal) :

| Touche | Action |
|---|---|
| Tab · ↑ ↓ · Entrée | section suivante · se déplacer · ouvrir (projet, diff, fichier, commit) |
| - | replier ou déplier la carte active |
| t · T · ← → | changer d'onglet (Modifs / Fichiers / Markdown) · replier / déplier un dossier |
| Espace (ou s) · u | indexer ou retirer de l'index · retirer |
| x · X | annuler les modifications du fichier · de tous (avec confirmation) |
| a · A | tout indexer · tout retirer de l'index |
| c · m · g | message de commit · amend · message rédigé par Claude |
| p · P · f · y | push · pull · fetch · synchroniser |
| b · z · Z | branches · remiser (stash) · appliquer la remise |

Dans la colonne d'aperçu (Alt+Maj+→ depuis le terminal le plus à droite, ou un clic) :

| Touche | Action |
|---|---|
| ↑ ↓ · j k | défiler d'une ligne |
| PgPréc · PgSuiv · Espace | défiler d'une page |
| Début · Fin · g G | haut · bas (la fin est alors suivie quand le fichier grandit) |
| Échap · q | fermer l'aperçu |
| Alt+Maj+← | revenir au terminal |

## Réglages

Facultatif : `~/.config/sidetty/config.toml` (partagé par les deux versions ;
`font` et `theme` ne valent que pour l'application de bureau, tandis que
`scrollback`, `shell`, `language`, `poll_interval`, `commit_message_command`,
`agents`, `agents_retention_days` et `restore_session` valent pour les deux) :

```toml
font = "JetBrains Mono 12"     # application de bureau seulement ; défaut : police à chasse fixe du système
scrollback = 10000             # les deux versions
shell = "/usr/bin/zsh"         # les deux versions ; défaut : ton shell de connexion
theme = "system"               # application de bureau seulement : "system", "dark" ou "light"
language = "auto"              # les deux versions : "auto" (système), "fr" ou "en"
poll_interval = 3              # les deux versions ; secondes entre deux sondages git avec le focus (min : 1)
agents = true                  # les deux versions ; false désactive le carré Agents, le balayage et les variables
agents_retention_days = 7      # les deux versions ; jours de rétention des journaux d'agents terminés (min : 1)
restore_session = true         # les deux versions ; restaure les onglets, divisions et dossiers au redémarrage
# Les deux versions : commande (chaîne ou tableau de chaînes) qui reçoit consigne + diff sur stdin
# et renvoie un message de commit :
# commit_message_command = "codex exec -"
# commit_message_command = ["codex", "exec", "-"]
```

Le thème choisi, les projets et la taille des panneaux sont mémorisés.

Variables d'environnement :

- `SIDETTY_NO_SETUP` : définie à une valeur non vide (par exemple
  `SIDETTY_NO_SETUP=1`), empêche l'affichage de l'assistant de premier lancement
  (pratique pour les scripts, les tests automatisés ou les démos).

## À savoir

- **Langue** : l'interface est disponible en **anglais** et en **français**. Tu
  peux changer de langue dans l'assistant (palette → **Réglages : assistant de
  configuration…**) ou via `language = "en"`, `"fr"` ou `"auto"` (langue du
  système) dans `~/.config/sidetty/config.toml`. D'autres traductions sont les
  bienvenues.
- **Linux uniquement.** Les portages macOS et Windows sont des contributions
  bienvenues : la version terminal s'appuie sur des bibliothèques qui gèrent déjà
  les deux, voir [CONTRIBUTING.md](CONTRIBUTING.md).
- L'aperçu est en **lecture seule** : sidetty n'est toujours pas un éditeur. Le
  Markdown suit CommonMark avec les tables, cases à cocher et texte barré de
  GitHub, plus les métadonnées YAML en première ligne. Les images affichent leur
  texte alternatif et leur adresse, les liens ne sont pas cliquables. Les
  fichiers de plus de 2 Mio et les fichiers binaires ne sont pas affichés.
- Certains terminaux hôtes gardent **Maj+PgPréc/PgSuiv** pour eux : la version
  terminal ne les reçoit alors jamais. Fais défiler à la molette, ou ouvre la
  barre de recherche (Alt+Maj+S) et utilise **PgPréc/PgSuiv**.
- Push et pull utilisent les identifiants déjà en place (agent ssh, gestionnaire
  d'identifiants git). sidetty ne demande jamais de mot de passe.
- La version terminal n'affiche pas d'images dans les panneaux (sixel, protocole
  graphique kitty). Coller une image dans Claude Code ou Codex fonctionne, car ces
  outils lisent eux-mêmes le presse-papiers.

## Organisation du dépôt

```
gtk/      application de bureau (Python, GTK 4, libadwaita, VTE)
tui/      version terminal (Rust, ratatui, alacritty_terminal)
themes/   thèmes de couleurs partagés par les deux
i18n/     traductions partagées par les deux
tests/    données de test partagées par les deux (journaux et discussions d'agents, documents Markdown, écriture de config.toml, liens du terminal)
docs/     guides de compilation, protocole des agents, captures, logo
```

## Licence

[MIT](LICENSE)
