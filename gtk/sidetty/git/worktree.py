"""Gestion des worktrees Git : détection du dépôt principal, analyse de
`git worktree list --porcelain`, dossier par défaut, construction des commandes
et exécution via `gitrepo.run_git`.

Bibliothèque standard uniquement, sans dépendance à GTK/gi.
"""

from __future__ import annotations

from dataclasses import dataclass
from enum import Enum
import os

from .. import git as gitrepo
from ..i18n import tr


@dataclass(frozen=True)
class Worktree:
    path: str
    head: str | None = None
    branch: str | None = None
    detached: bool = False
    prunable: bool = False
    bare: bool = False


class AddMode(str, Enum):
    NEW_BRANCH = "new_branch"
    EXISTING_LOCAL = "existing_local"
    REMOTE = "remote"


def _trim_trailing_slashes(path: str) -> str:
    if path == "/":
        return "/"
    trimmed = path.rstrip("/")
    if not trimmed and path.startswith("/"):
        return "/"
    return trimmed


def main_repo_of(git_dir: str, common_dir: str) -> str | None:
    """Renvoie le dépôt principal si `(git_dir, common_dir)` décrit un worktree lié,
    sinon `None`. Les deux chemins proviennent de
    `git rev-parse --path-format=absolute --git-dir --git-common-dir`."""
    gd = _trim_trailing_slashes(git_dir.strip())
    cd = _trim_trailing_slashes(common_dir.strip())
    if not gd or not cd or gd == cd:
        return None
    if os.path.basename(cd) == ".git":
        parent = os.path.dirname(cd)
        return parent or None
    return cd


def main_repo_from_rev_parse(output: str) -> str | None:
    """Analyse la sortie de `git rev-parse --path-format=absolute --git-dir --git-common-dir`."""
    lines = output.splitlines()
    if len(lines) < 2:
        return None
    return main_repo_of(lines[0], lines[1])


def parse_porcelain(output: str) -> list[Worktree]:
    """Analyse la sortie de `git worktree list --porcelain`."""
    result: list[Worktree] = []
    current: dict[str, object] | None = None

    def flush() -> None:
        nonlocal current
        if current is not None:
            result.append(
                Worktree(
                    path=str(current["path"]),
                    head=current["head"],  # type: ignore[arg-type]
                    branch=current["branch"],  # type: ignore[arg-type]
                    detached=bool(current["detached"]),
                    prunable=bool(current["prunable"]),
                    bare=bool(current["bare"]),
                )
            )
            current = None

    for raw_line in output.splitlines():
        line = raw_line.rstrip("\r")
        if not line:
            flush()
            continue
        if line.startswith("worktree "):
            flush()
            current = {
                "path": line[len("worktree ") :],
                "head": None,
                "branch": None,
                "detached": False,
                "prunable": False,
                "bare": False,
            }
            continue
        if current is None:
            continue
        if line.startswith("HEAD "):
            current["head"] = line[len("HEAD ") :]
        elif line.startswith("branch "):
            refname = line[len("branch ") :]
            current["branch"] = refname.removeprefix("refs/heads/")
        elif line == "detached":
            current["detached"] = True
        elif line == "bare":
            current["bare"] = True
        elif line == "prunable" or line.startswith("prunable "):
            current["prunable"] = True

    flush()
    return result


def default_folder(main_repo: str | os.PathLike[str], branch: str) -> str:
    """Calcule le dossier par défaut : `<parent>/<nom>.<branche avec / remplacés par ->`."""
    clean = _trim_trailing_slashes(os.fspath(main_repo))
    name = os.path.basename(clean)
    parent = os.path.dirname(clean)
    safe_branch = branch.replace("/", "-")
    folder_name = f"{name}.{safe_branch}" if safe_branch else name
    return os.path.join(parent, folder_name) if parent else folder_name


def add_argv(branch: str, folder: str | os.PathLike[str], mode: AddMode | str) -> list[str]:
    """Construit les arguments git pour `git worktree add` selon les trois cas. Dossier et branche
    passent après `--` : une branche nommée `--orphan` (possible avec `git update-ref`) n'est pas
    lue comme une option ; git ouvre alors un worktree détaché sur son commit."""
    mode_enum = AddMode(mode)
    folder_s = os.fspath(folder)
    if mode_enum == AddMode.NEW_BRANCH:
        return ["worktree", "add", "-b", branch, "--", folder_s]
    if mode_enum == AddMode.EXISTING_LOCAL:
        return ["worktree", "add", "--", folder_s, branch]
    if mode_enum == AddMode.REMOTE:
        local = branch.split("/", 1)[1] if "/" in branch else branch
        return ["worktree", "add", "--track", "-b", local, "--", folder_s, branch]
    raise ValueError(f"cas inconnu : {mode!r}")


def remove_argv(folder: str | os.PathLike[str]) -> list[str]:
    """Construit les arguments git pour `git worktree remove` (sans `--force`)."""
    return ["worktree", "remove", "--", os.fspath(folder)]


def resolve_add_mode(branch: str, local_branches: list[str] | set[str], remote_branches: list[str] | set[str]) -> AddMode:
    """Détermine le mode d'ajout (`NEW_BRANCH`, `EXISTING_LOCAL` ou `REMOTE`) selon les branches connues."""
    if branch in local_branches:
        return AddMode.EXISTING_LOCAL
    if branch in remote_branches:
        return AddMode.REMOTE
    return AddMode.NEW_BRANCH


def folder_branch_name(branch: str, mode: AddMode | str) -> str:
    """Nom de branche utilisé pour le dossier par défaut (`origin/feat/x` → `feat/x` en mode distant)."""
    if AddMode(mode) == AddMode.REMOTE and "/" in branch:
        return branch.split("/", 1)[1]
    return branch


def insert_index(projects: list[tuple[str, str | None]], main_repo: str) -> int:
    """Position où insérer un worktree de `main_repo` : juste après `main_repo` et ses
    autres worktrees déjà groupés à la suite, sans modifier l'ordre des projets existants."""
    main_idx = next((i for i, (path, _wt) in enumerate(projects) if path == main_repo), None)
    if main_idx is None:
        return len(projects)
    pos = main_idx + 1
    while pos < len(projects) and projects[pos][1] == main_repo:
        pos += 1
    return pos


def _project_groups(projects):
    """Indexe les worktrees une fois pour la liste ou le rail."""
    children = {path: [] for path, _ in projects}
    for i, (_, parent) in enumerate(projects):
        if parent in children:
            children[parent].append(i)
    for i, (path, parent) in enumerate(projects):
        if parent not in children:
            yield i, path, children[path]


def project_rows(
    projects: list[tuple[str, str | None]],
    expanded: list[str],
    branches: dict[str, list[str]] | None = None,
    expanded_branches: list[str] | tuple[str, ...] = (),
) -> list[tuple]:
    """Lignes de la liste des projets : chaque dépôt, suivi de ses worktrees. À partir de deux
    worktrees, ils sont regroupés sous une ligne repliable, dépliée si le dépôt est dans
    `expanded`. Un worktree dont le dépôt n'est pas ouvert reste un projet ordinaire.
    Viennent ensuite les branches locales du dépôt (`branches`, dans l'ordre donné), à partir de
    deux, sous une ligne repliable dépliée si le dépôt est dans `expanded_branches`.
    Chaque ligne vaut `("project", indice)`, `("worktrees", dépôt, nombre, déplié)`,
    `("branches", dépôt, nombre, déplié)` ou `("branch", dépôt, nom)`. Même calcul dans
    tui/src/git/worktree.rs (`tests/fixtures/branches/cases.toml`)."""
    branches = branches or {}
    rows: list[tuple] = []
    for i, path, kids in _project_groups(projects):
        rows.append(("project", i))
        if len(kids) >= 2:
            is_open = path in expanded
            rows.append(("worktrees", path, len(kids), is_open))
            if is_open:
                rows.extend(("project", j) for j in kids)
        else:
            rows.extend(("project", j) for j in kids)
        names = branches.get(path) or []
        if len(names) >= 2:
            is_open = path in expanded_branches
            rows.append(("branches", path, len(names), is_open))
            if is_open:
                rows.extend(("branch", path, name) for name in names)
    return rows


def rail_groups(projects: list[tuple[str, str | None]]) -> list[list[int]]:
    """Projets du rail (barre latérale rétractée) : un worktree dont le dépôt est ouvert n'y a pas
    de ligne à lui (son initiale serait celle du dépôt), il compte avec son dépôt. Chaque élément :
    l'indice du projet affiché, suivi de ceux des worktrees qu'il représente."""
    return [[i, *kids] for i, _, kids in _project_groups(projects)]


def filter_openable_worktrees(worktrees: list[Worktree], main_repo: str, open_paths: list[str]) -> list[Worktree]:
    """Filtre la sortie de `list_worktrees` pour « Ouvrir un worktree » : retire le dépôt nu,
    le dépôt principal et les worktrees déjà ouverts, tout en gardant les entrées `prunable`."""
    main_norm = os.path.realpath(main_repo)
    open_norm = {os.path.realpath(p) for p in open_paths}
    result: list[Worktree] = []
    for wt in worktrees:
        if wt.bare:
            continue
        p = os.path.realpath(wt.path)
        if p == main_norm or p in open_norm:
            continue
        result.append(wt)
    return result


def detect_main_repo(path: str | os.PathLike[str]) -> str | None:
    """Détecte si `path` est un worktree lié et renvoie son dépôt principal."""
    try:
        proc = gitrepo.run_git(
            ["rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir"],
            os.fspath(path),
            timeout=10,
            check=False,
        )
    except gitrepo.GitError:
        return None
    if proc.returncode != 0:
        return None
    return main_repo_from_rev_parse(proc.stdout.decode("utf-8", "replace"))


def list_worktrees(repo_path: str | os.PathLike[str]) -> list[Worktree]:
    """Liste les worktrees du dépôt via `git worktree list --porcelain`."""
    proc = gitrepo.run_git(
        ["worktree", "list", "--porcelain"],
        os.fspath(repo_path),
        timeout=15,
        check=True,
    )
    return parse_porcelain(proc.stdout.decode("utf-8", "replace"))


def linked_worktrees(root: str, git_dir: str) -> list[str] | None:
    """Worktrees liés du dépôt principal `root` (dossiers existants, chemins réels), pour les
    afficher sous leur dépôt même quand ils ont été créés hors de sidetty (par un agent, en
    ligne de commande). Sans dossier `worktrees` dans `git_dir`, git n'est pas lancé. `None` si
    git échoue : on ne conclut alors rien."""
    if not os.path.isdir(os.path.join(git_dir, "worktrees")):
        return []
    try:
        listed = list_worktrees(root)
    except gitrepo.GitError:
        return None
    main = os.path.realpath(root)
    result = []
    for wt in listed:
        if wt.bare or wt.prunable or not os.path.isdir(wt.path):
            continue
        path = os.path.realpath(wt.path)
        if path != main:
            result.append(path)
    return result


def sync_worktrees(
    main_repo: str,
    found: list[str],
    projects: list[tuple[str, str | None]],
    hidden: list[str],
) -> tuple[list[str], list[str]]:
    """Compare les worktrees trouvés (`found`) aux projets ouverts : renvoie ceux à ajouter sous
    `main_repo` (ni déjà ouverts, ni retirés de la liste par l'utilisateur, `hidden`) et les
    projets worktrees de `main_repo` qui n'existent plus (absents de `found` et du disque)."""
    open_paths = {path for path, _of in projects}
    add = [p for p in found if p not in open_paths and p not in hidden]
    gone = [path for path, of in projects if of == main_repo and path not in found and not os.path.exists(path)]
    return add, gone


def add_worktree(
    repo_path: str | os.PathLike[str],
    branch: str,
    folder: str | os.PathLike[str],
    mode: AddMode | str,
) -> str:
    """Crée un worktree via `git worktree add` ; lève `gitrepo.GitError` avec le message git en cas d'échec.
    Une « nouvelle » branche qui existe déjà (fenêtre validée avant d'avoir lu la liste des
    branches) est ouverte telle quelle au lieu d'échouer."""
    if AddMode(mode) == AddMode.NEW_BRANCH and local_branch_exists(repo_path, branch):
        mode = AddMode.EXISTING_LOCAL
    proc = gitrepo.run_git(
        add_argv(branch, folder, mode),
        os.fspath(repo_path),
        timeout=30,
        check=True,
    )
    return proc.stdout.decode("utf-8", "replace")


def local_branch_exists(repo_path: str | os.PathLike[str], branch: str) -> bool:
    proc = gitrepo.run_git(["rev-parse", "--verify", "-q", f"refs/heads/{branch}"], os.fspath(repo_path), check=False)
    return proc.returncode == 0


def remove_worktree(
    main_repo_path: str | os.PathLike[str],
    folder: str | os.PathLike[str],
) -> str:
    """Supprime un worktree depuis le dépôt principal (sans `--force`) ; lève `gitrepo.GitError` si refusé."""
    proc = gitrepo.run_git(
        remove_argv(folder),
        os.fspath(main_repo_path),
        timeout=30,
        check=True,
    )
    return proc.stdout.decode("utf-8", "replace")


def _between_quotes_after(text: str, markers: tuple[str, ...]) -> str | None:
    for marker in markers:
        i = text.find(marker)
        if i >= 0:
            return text[i + len(marker):].split("'", 1)[0]
    return None


def _between_quotes_before(text: str, markers: tuple[str, ...]) -> str | None:
    for marker in markers:
        i = text.find(marker)
        if i >= 0:
            head = text[:i]
            j = head.rfind("'")
            if j >= 0:
                return head[j + 1:]
    return None


def classify_error(raw: str) -> tuple[str, str] | None:
    """Erreur de `git worktree add` / `remove` reconnue : `(genre, valeur)` où la valeur est le chemin
    ou le nom de branche extrait du message (vide s'il n'y en a pas). Messages anglais et français
    de git ; `None` pour un message inconnu. Cas partagés : `tests/fixtures/worktrees/errors.toml`."""
    value = _between_quotes_after(raw, ("already used by worktree at '", "already checked out at '"))
    if value is not None:
        return ("branch-in-use", value)
    # Avant « dossier existant » : « a branch named 'x' already exists » finit pareil.
    value = _between_quotes_after(raw, ("a branch named '", "Une branche nommée '"))
    if value is not None:
        return ("branch-exists", value)
    value = _between_quotes_before(raw, ("' is not a valid branch name", "' n'est pas un nom de branche valide"))
    if value is not None:
        return ("invalid-branch-name", value)
    value = _between_quotes_before(raw, ("' already exists", "' existe déjà"))
    if value is not None:
        return ("folder-exists", value)
    for marker in ("invalid reference: ", "référence invalide : "):
        i = raw.find(marker)
        if i >= 0:
            rest = raw[i + len(marker):].splitlines()
            return ("invalid-reference", rest[0].strip() if rest else "")
    if "contains modified or untracked files" in raw or "contient des fichiers modifiés ou non-suivis" in raw:
        return ("dirty", "")
    if "cannot remove a locked working tree" in raw or "impossible de supprimer un arbre de travail verrouillé" in raw:
        return ("locked", "")
    return None


def _shorten_home(path: str) -> str:
    home = os.path.expanduser("~")
    if home and home != "/" and (path == home or path.startswith(home + os.sep)):
        return "~" + path[len(home):]
    return path


def error_body(raw: str) -> str:
    """Texte d'erreur à montrer : l'explication en clair et ce qu'il faut faire, puis le message brut
    de git ; le message brut seul si l'erreur n'est pas reconnue."""
    found = classify_error(raw)
    if found is None:
        return raw
    kind, value = found
    if kind == "branch-in-use":
        text = tr(
            "Cette branche est déjà ouverte dans un autre worktree : {path}. Ouvre-le avec « Projet : ouvrir un worktree… ».",
            path=_shorten_home(value),
        )
    elif kind == "folder-exists":
        text = tr("Le dossier {path} existe déjà. Choisis un autre dossier.", path=value)
    elif kind == "branch-exists":
        text = tr("Une branche « {name} » existe déjà. Choisis un autre nom, ou sélectionne cette branche dans la liste.", name=value)
    elif kind == "invalid-branch-name":
        text = tr("« {name} » n'est pas un nom de branche valide : évite les espaces et les caractères ~ ^ : ? * [ \\.", name=value)
    elif kind == "invalid-reference":
        text = tr("Branche introuvable : {name}.", name=value)
    elif kind == "dirty":
        text = tr("Ce worktree contient des fichiers modifiés ou nouveaux. Commite-les ou annule-les, puis recommence : rien n'a été supprimé.")
    elif kind == "locked":
        text = tr("Ce worktree est verrouillé. Déverrouille-le avec « git worktree unlock », puis recommence.")
    else:
        return raw
    return f"{text}\n\n{tr('Message de Git :')}\n{raw}"
