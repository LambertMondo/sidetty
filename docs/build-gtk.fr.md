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

## Installer une release (recommandé)

```sh
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh
```

L'installeur vérifie les dépendances ci-dessus, puis télécharge seulement
l'application de bureau depuis la dernière release : `sidetty-gtk-vX.Y.Z.tar.gz`
(environ 220 Ko, la même pour toutes les architectures) et son empreinte SHA-256.
Il range l'application dans `~/.local/share/sidetty/desktop/vX.Y.Z` et ajoute la
commande `sidetty` dans `~/.local/bin`, l'entrée du menu des applications et
l'icône. Aucun droit root requis.

- **Mettre à jour :** relance la même commande. Le bouton `Installer` de l'avis
  de nouvelle version la tape pour toi. La version précédente reste jusqu'à la
  mise à jour suivante, car elle tourne peut-être encore.
- **Une version précise :** `SIDETTY_VERSION=v0.6.0` avant `sh`.
- **Une archive déjà téléchargée :** `sh install-gtk.sh --archive sidetty-gtk-v0.6.0.tar.gz`
  (vérifiée avec le fichier `.sha256` posé à côté).
- **Désinstaller :** ajoute `-s -- --uninstall` après `sh`. Tes réglages restent
  dans `~/.config/sidetty`.

## Lancer depuis les sources

```sh
git clone https://github.com/LambertMondo/sidetty.git
cd sidetty/gtk
./bin/sidetty            # ou : /usr/bin/python3 -m sidetty
```

`bin/sidetty` utilise toujours le Python du système (`/usr/bin/python3`), où
PyGObject est installé, même si un virtualenv est actif dans ton shell.

## Installer depuis les sources

```sh
./install.sh
```

Le script crée la commande `sidetty` dans `~/.local/bin`. C'est un lien vers les
sources : un `git pull` suffit pour mettre à jour. Il ajoute aussi sidetty au
menu des applications. Il prend la place d'une release installée avec
`install-gtk.sh`, et inversement. Pour le retirer : `./install.sh --uninstall`.
Tes réglages restent dans `~/.config/sidetty`.

`python3 gtk/package.py` construit l'archive de release et son empreinte dans
`dist/`, à partir des fichiers suivis par git, thèmes et traductions partagés
copiés dedans. Le workflow de release la lance pour chaque tag `v*` et refuse un
tag qui n'est pas la version de l'application.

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
  install.sh         installation utilisateur : commande, entrée de menu, icône (aussi dans l'archive de release)
  package.py         construit l'archive de release sidetty-gtk-vX.Y.Z.tar.gz
  data/              modèle d'entrée de menu
  sidetty/           le paquet Python
    __main__.py      point d'entrée (`python3 -m sidetty`, `sidetty agent`)
    app.py           application GTK, raccourcis, aiguillage au premier lancement
    window.py        fenêtre, projets, rafraîchissement git, palette, thèmes
    launch/          sidetty-tui lancé depuis un terminal de sidetty, nouvelles versions
    config/          config.toml, état et sessions sauvegardés, thèmes, logique du premier lancement
    git/             appels à git et analyse de leurs sorties, worktrees, couloirs du graphe, modèle de diff
    agents/          découverte des agents et lanceur `sidetty agent`
    files/           listage des fichiers, documents Markdown, ouverture rapide, recherche, éditeur
    text/            analyseur Markdown vers le modèle commun, liens, coloration syntaxique
    terminal/        historique des terminaux et suivi des commandes longues
    ui/              widgets GTK : sidebar/, tabs/ (terminaux, agents, diffs, aperçu), dialogs/
    i18n.py          lit data/i18n/ (traductions et consignes de commit)
    util.py          tâches en arrière-plan et petits utilitaires GTK
    data/            feuille de style, icônes, et liens vers les thèmes et traductions partagés
```

Hors de `ui/`, seuls `app.py`, `window.py` et `util.py` importent GTK : les tests
tournent sans. Voir [CONTRIBUTING.md](../CONTRIBUTING.md#organisation-du-code)
pour les dossiers communs avec la version terminal.
