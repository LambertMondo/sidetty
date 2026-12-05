# Compiler l'application de bureau (GTK)

[English](build-gtk.md)

L'application de bureau est un programme Python. Rien n'est à compiler : il lui
faut seulement GTK 4, libadwaita et VTE avec leurs liaisons Python, que ta
distribution fournit.

## Prérequis

| Composant | Minimum | Remarques |
|---|---|---|
| Linux | toute distribution récente | VTE (le moteur du terminal GNOME) n'existe pas sous Windows |
| Python | 3.11 | utilise `tomllib` |
| GTK | 4.12 | |
| libadwaita | 1.5 | 1.8+ pour la fenêtre des raccourcis, sinon la palette de commandes la remplace |
| VTE pour GTK 4 | 0.76 | le typelib `Vte-3.91` |
| PyGObject, pycairo | paquets de la distribution | |
| git | 2.30 | |

## Installer les dépendances

**Ubuntu 24.04+ / Debian 13+** (testé sur Ubuntu 26.04) :

```sh
sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91 python3-pygments
```

**Fedora 40+** (non testé par l'auteur) :

```sh
sudo dnf install git python3-gobject python3-cairo gtk4 libadwaita vte291-gtk4 python3-pygments
```

**Arch Linux** (non testé par l'auteur) :

```sh
sudo pacman -S git python-gobject python-cairo gtk4 libadwaita vte4 python-pygments
```

Vérifier que tout est trouvé :

```sh
/usr/bin/python3 -c 'import gi; gi.require_version("Gtk","4.0"); gi.require_version("Adw","1"); gi.require_version("Vte","3.91"); print("ok")'
```

## Lancer depuis les sources

```sh
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/gtk
./bin/sidetty            # ou : /usr/bin/python3 -m sidetty
```

`bin/sidetty` utilise toujours le Python du système (`/usr/bin/python3`), où
PyGObject est installé, même si un virtualenv est actif dans ton shell.

## Installer pour ton utilisateur

```sh
./install.sh
```

Le script crée la commande `sidetty` dans `~/.local/bin`. C'est un lien vers les
sources : un `git pull` suffit pour mettre à jour. Il ajoute aussi sidetty au
menu des applications. Pour le retirer : `./install.sh --uninstall`. Tes réglages
restent dans `~/.config/sidetty`.

## En cas de problème

- **`Namespace Vte not available for version 3.91`** : il manque la version GTK 4
  de VTE (`gir1.2-vte-3.91`, `vte291-gtk4` ou `vte4` selon la distribution).
- **`No module named 'gi'`** : tu lances un autre Python (virtualenv, pyenv,
  conda…). Utilise `bin/sidetty` ou `/usr/bin/python3 -m sidetty`.
- **La fenêtre s'ouvre mais le panneau git reste vide** : vérifie que `git` est
  dans ton `PATH` et que le dossier est un dépôt (sinon le panneau propose d'en
  initialiser un).

## Organisation

```
gtk/
  bin/sidetty        lanceur (Python du système)
  install.sh         installation utilisateur : commande, entrée de menu, icône
  data/              modèle d'entrée de menu
  sidetty/           le paquet Python
    app.py           application GTK, raccourcis, aiguillage au premier lancement
    window.py        fenêtre, projets, rafraîchissement git, palette, thèmes
    first_run.py     logique de l'assistant de premier lancement (sans gi)
    config_edit.py   écriture ciblée de config.toml (sans gi)
    setup_window.py  fenêtre GTK de l'assistant de premier lancement (6 étapes, aperçus en direct)
    project_view.py  onglets d'un projet (terminaux, diffs)
    terminal.py      terminal VTE, divisions, plein écran d'un panneau
    git_panel.py     contrôle de source : branche, synchro, commit, modifications, onglets
    files_panel.py   arborescence des fichiers et liste des documents Markdown
    files.py         listage de dossiers, ignorés git, documents Markdown, lecture d'aperçu
    markdown.py      analyseur Markdown (bibliothèque standard) vers le modèle commun
    md_view.py       colonne d'aperçu (rendu Markdown et texte brut)
    graph_view.py    graphe des commits
    gitrepo.py       appels à git et analyse de leurs sorties
    palette.py       palette de commandes
    themes.py        lit ../../themes/themes.toml
    i18n.py          lit ../../i18n/ (traductions et consignes de commit)
    logo.py          le logo dessiné dans les espaces vides
```
