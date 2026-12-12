"""Exploration des fichiers d'un projet (listage, ignorés git, Markdown, aperçu).

Bibliothèque standard uniquement, sans dépendance à GTK/gi.
"""

from __future__ import annotations

import os
import re
import stat
from dataclasses import dataclass

from .. import git as gitrepo
from ..agents import strip_ansi
from ..i18n import tr

MAX_DIR_ENTRIES = 2_000
MAX_MD_RESULTS = 500
MAX_WALK_DEPTH = 12
MAX_WALK_ENTRIES = 50_000
MAX_PREVIEW_BYTES = 2 * 1024 * 1024
BINARY_PROBE_BYTES = 8 * 1024
FRESH_SECS = 5 * 60

MD_EXTENSIONS = frozenset(("md", "markdown", "mdown", "mkd", "mdx"))
SKIP_DIRS = frozenset((".git", "node_modules", "target", ".venv", "venv", "__pycache__", "dist", "build"))

_STATUS_PRIORITY = {
    "conflict": 4,
    "unstaged": 3,
    "untracked": 2,
    "staged": 1,
}


@dataclass(frozen=True)
class DirEntryItem:
    name: str
    rel_path: str
    is_dir: bool
    is_symlink: bool

    @property
    def can_expand(self) -> bool:
        """Un lien symbolique vers un dossier ne se déplie jamais."""
        return self.is_dir and not self.is_symlink


@dataclass(frozen=True)
class DirListing:
    entries: list[DirEntryItem]
    truncated: int = 0
    unreadable: bool = False


@dataclass(frozen=True)
class MdFile:
    rel_path: str
    name: str
    directory: str
    mtime: int
    mtime_ns: int


@dataclass(frozen=True)
class PreviewData:
    kind: str  # text | too_large | binary | error
    text: str = ""
    is_markdown: bool = False
    message: str = ""
    mtime_ns: int = 0
    size: int = 0


def is_markdown_path(path: str) -> bool:
    """Indique si le chemin porte une extension Markdown reconnue (sans casse)."""
    _, ext = os.path.splitext(path)
    return ext.lstrip(".").lower() in MD_EXTENSIONS


def is_hidden_path(rel: str) -> bool:
    """Chemin caché : un de ses dossiers, ou le fichier lui-même, a un nom qui commence par un point."""
    return any(part.startswith(".") for part in rel.split("/"))


def in_markdown_tab(rel: str) -> bool:
    """Fichier retenu par l'onglet Markdown : extension Markdown, hors dossiers et fichiers cachés
    (skills et agents des outils d'IA dans `.agents/` ou `.claude/`, `.github/`…), qui restent
    ouverts depuis l'onglet Fichiers. Même règle dans tui/src/files/mod.rs
    (`tests/fixtures/md_groups/cases.toml`)."""
    return is_markdown_path(rel) and not is_hidden_path(rel)


def file_stamp(path: str) -> tuple[int, int] | None:
    """Renvoie `(mtime_ns, size)` pour un fichier régulier, ou `None` s'il a disparu."""
    try:
        st = os.stat(path)
    except OSError:
        return None
    if not stat.S_ISREG(st.st_mode):
        return None
    return st.st_mtime_ns, st.st_size


def format_size(size: int) -> str:
    """Formate une taille en Mio/Gio dans la langue active."""
    mib = 1024.0 * 1024.0
    gib = 1024.0 * 1024.0 * 1024.0
    if size >= gib:
        return tr("{n} Gio", n=f"{size / gib:.1f}")
    return tr("{n} Mio", n=f"{size / mib:.1f}")


def list_dir(project_root: str, rel_dir: str = "") -> DirListing:
    """Liste les entrées directes d'un dossier du projet (dossiers d'abord, casse ignorée, `.git` caché)."""
    target = os.path.join(project_root, rel_dir) if rel_dir else project_root
    try:
        entries_raw = list(os.scandir(target))
    except OSError:
        return DirListing(entries=[], truncated=0, unreadable=True)

    items: list[DirEntryItem] = []
    for entry in entries_raw:
        name = entry.name
        if name == ".git":
            continue
        try:
            is_symlink = entry.is_symlink()
            is_dir = entry.is_dir(follow_symlinks=True) if is_symlink else entry.is_dir(follow_symlinks=False)
        except OSError:
            continue
        rel_path = f"{rel_dir}/{name}" if rel_dir else name
        items.append(DirEntryItem(name=name, rel_path=rel_path, is_dir=is_dir, is_symlink=is_symlink))

    items.sort(key=lambda e: (not e.is_dir, e.name.lower(), e.name))
    truncated = max(0, len(items) - MAX_DIR_ENTRIES)
    if truncated:
        items = items[:MAX_DIR_ENTRIES]
    return DirListing(entries=items, truncated=truncated, unreadable=False)


def git_ignored(project_root: str) -> set[str]:
    """Renvoie l'ensemble des chemins ignorés par git relativement à `project_root`."""
    try:
        proc = gitrepo.run_git(
            ["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"],
            project_root,
            timeout=15,
            check=False,
        )
    except gitrepo.GitError:
        return set()
    if proc.returncode != 0:
        return set()
    result: set[str] = set()
    for part in proc.stdout.split(b"\0"):
        if not part:
            continue
        text = part.decode("utf-8", "replace").rstrip("/")
        if text:
            result.add(text)
    return result


def is_ignored(rel_path: str, ignored: set[str]) -> bool:
    """Indique si `rel_path` ou l'un de ses dossiers parents figure dans `ignored`."""
    if not ignored:
        return False
    clean = rel_path.rstrip("/")
    if clean in ignored:
        return True
    pos = clean.rfind("/")
    while pos != -1:
        clean = clean[:pos]
        if clean in ignored:
            return True
        pos = clean.rfind("/")
    return False


def git_status_maps(project_root: str, repo_root: str, status) -> tuple[dict[str, tuple[str, str]], set[str]]:
    """Traduit les chemins du statut git (relatifs à `repo_root`) vers `project_root`.

    Renvoie `(map chemin_rel -> (code, group), ensemble des dossiers contenant une modification)`.
    """
    files: dict[str, tuple[str, str]] = {}
    dirty_dirs: set[str] = set()
    if status is None or not repo_root:
        return files, dirty_dirs

    proj_real = os.path.realpath(project_root)
    repo_real = os.path.realpath(repo_root)
    try:
        rel_proj = os.path.relpath(proj_real, repo_real)
    except ValueError:
        return files, dirty_dirs
    if rel_proj == ".":
        prefix = ""
    elif rel_proj == ".." or rel_proj.startswith(".." + os.sep):
        return files, dirty_dirs
    else:
        prefix = rel_proj.replace(os.sep, "/").strip("/") + "/"

    for change in (*status.conflicts, *status.unstaged, *status.untracked, *status.staged):
        path = change.path
        if prefix:
            if not path.startswith(prefix):
                continue
            rel = path[len(prefix) :]
        else:
            rel = path
        if not rel:
            continue
        prev = files.get(rel)
        if prev is None or _STATUS_PRIORITY.get(change.group, 0) > _STATUS_PRIORITY.get(prev[1], 0):
            files[rel] = (change.code, change.group)
        pos = rel.rfind("/")
        while pos != -1:
            parent = rel[:pos]
            dirty_dirs.add(parent)
            pos = parent.rfind("/")

    return files, dirty_dirs


def md_rows(files: list[MdFile], expanded: set[str]) -> list[tuple]:
    """Fichiers Markdown groupés par dossier : `("dir", dossier, [indices], ouvert)` puis, pour un
    dossier ouvert, `("file", indice)`. Racine du projet d'abord, puis les dossiers par ordre
    alphabétique (sans tenir compte des majuscules) ; fichiers par nom. Un dossier est ouvert s'il
    est dans `expanded`, ou s'il est le seul. Même calcul que `md_rows` dans tui/src/files/mod.rs."""
    groups: dict[str, list[int]] = {}
    for i, md in enumerate(files):
        groups.setdefault(md.directory, []).append(i)
    ordered = sorted(groups, key=lambda d: (d != "", d.lower(), d))
    single = len(ordered) == 1
    rows: list[tuple] = []
    for directory in ordered:
        members = sorted(groups[directory], key=lambda i: (files[i].name.lower(), files[i].name))
        is_open = single or directory in expanded
        rows.append(("dir", directory, members, is_open))
        if is_open:
            rows.extend(("file", i) for i in members)
    return rows


def md_row_key(row: tuple, files: list[MdFile]) -> str:
    """Clé stable d'une ligne de l'onglet Markdown : chemin du fichier, ou dossier suivi de `/`."""
    return f"{row[1]}/" if row[0] == "dir" else files[row[1]].rel_path


def _split_rel(rel: str) -> tuple[str, str]:
    pos = rel.rfind("/")
    if pos == -1:
        return "", rel
    return rel[:pos], rel[pos + 1 :]


def _list_markdown_git(project_root: str) -> list[MdFile] | None:
    try:
        proc = gitrepo.run_git(
            ["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
            project_root,
            timeout=15,
            check=False,
        )
    except gitrepo.GitError:
        return None
    if proc.returncode != 0:
        return None
    results: list[MdFile] = []
    seen: set[str] = set()
    for part in proc.stdout.split(b"\0"):
        if not part:
            continue
        rel = part.decode("utf-8", "replace")
        if rel in seen or not in_markdown_tab(rel):
            continue
        seen.add(rel)
        full = os.path.join(project_root, rel)
        try:
            lst = os.lstat(full)
        except OSError:
            continue
        if stat.S_ISLNK(lst.st_mode):
            try:
                st = os.stat(full)
            except OSError:
                continue
            if not stat.S_ISREG(st.st_mode):
                continue
            mtime_ns = st.st_mtime_ns
            mtime = int(st.st_mtime)
        elif stat.S_ISREG(lst.st_mode):
            mtime_ns = lst.st_mtime_ns
            mtime = int(lst.st_mtime)
        else:
            continue
        directory, name = _split_rel(rel)
        results.append(MdFile(rel_path=rel, name=name, directory=directory, mtime=mtime, mtime_ns=mtime_ns))
    return results


def _list_markdown_walk(project_root: str) -> list[MdFile]:
    results: list[MdFile] = []
    visited = 0
    stack: list[tuple[str, str, int]] = [(project_root, "", 0)]

    while stack:
        dir_path, rel_dir, depth = stack.pop()
        try:
            it = os.scandir(dir_path)
        except OSError:
            continue
        with it:
            for entry in it:
                visited += 1
                if visited > MAX_WALK_ENTRIES:
                    return results
                try:
                    if entry.is_symlink():
                        continue
                    is_dir = entry.is_dir(follow_symlinks=False)
                except OSError:
                    continue
                name = entry.name
                if name.startswith("."):
                    continue
                rel = f"{rel_dir}/{name}" if rel_dir else name
                if is_dir:
                    if name in SKIP_DIRS or depth >= MAX_WALK_DEPTH:
                        continue
                    stack.append((entry.path, rel, depth + 1))
                elif in_markdown_tab(rel):
                    try:
                        st = entry.stat(follow_symlinks=False)
                    except OSError:
                        continue
                    if not stat.S_ISREG(st.st_mode):
                        continue
                    directory, fname = _split_rel(rel)
                    results.append(
                        MdFile(
                            rel_path=rel,
                            name=fname,
                            directory=directory,
                            mtime=int(st.st_mtime),
                            mtime_ns=st.st_mtime_ns,
                        )
                    )
    return results


def list_markdown_files(project_root: str, is_git_repo: bool) -> list[MdFile]:
    """Liste les fichiers Markdown du projet (hors chemins cachés, voir `in_markdown_tab`), du plus
    récent au plus ancien."""
    results = _list_markdown_git(project_root) if is_git_repo else None
    if results is None:
        results = _list_markdown_walk(project_root)
    results.sort(key=lambda m: (-m.mtime_ns, m.rel_path))
    if len(results) > MAX_MD_RESULTS:
        results = results[:MAX_MD_RESULTS]
    return results


def _list_project_files_git(project_root: str) -> list[str] | None:
    try:
        proc = gitrepo.run_git(
            ["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
            project_root,
            timeout=15,
            check=False,
        )
    except gitrepo.GitError:
        return None
    if proc.returncode != 0:
        return None
    results: list[str] = []
    for part in proc.stdout.split(b"\0"):
        if not part:
            continue
        rel = part.decode("utf-8", "replace")
        full = os.path.join(project_root, rel)
        try:
            lst = os.lstat(full)
        except OSError:
            continue
        if stat.S_ISLNK(lst.st_mode):
            try:
                st = os.stat(full)
            except OSError:
                continue
            if not stat.S_ISREG(st.st_mode):
                continue
        elif not stat.S_ISREG(lst.st_mode):
            continue
        results.append(rel)
    return results


def _list_project_files_walk(project_root: str) -> list[str]:
    results: list[str] = []
    visited = 0
    stack: list[tuple[str, str, int]] = [(project_root, "", 0)]

    while stack:
        dir_path, rel_dir, depth = stack.pop()
        try:
            it = os.scandir(dir_path)
        except OSError:
            continue
        with it:
            for entry in it:
                visited += 1
                if visited > MAX_WALK_ENTRIES:
                    return results
                try:
                    if entry.is_symlink():
                        continue
                    is_dir = entry.is_dir(follow_symlinks=False)
                except OSError:
                    continue
                name = entry.name
                rel = f"{rel_dir}/{name}" if rel_dir else name
                if is_dir:
                    if name in SKIP_DIRS or depth >= MAX_WALK_DEPTH:
                        continue
                    stack.append((entry.path, rel, depth + 1))
                else:
                    try:
                        if entry.is_file(follow_symlinks=False):
                            results.append(rel)
                    except OSError:
                        continue
    return results


def list_project_files(project_root: str, is_git_repo: bool) -> list[str]:
    """Liste tous les fichiers du projet (chemins relatifs triés), via git si le dossier est un dépôt,
    sinon par parcours borné."""
    results = _list_project_files_git(project_root) if is_git_repo else None
    if results is None:
        results = _list_project_files_walk(project_root)
    return sorted(set(results))


_CONTROL_RE = re.compile("[\x00-\x08\x0b-\x1f\x7f-\x9f]")


def clean_preview_text(text: str) -> str:
    """Texte affichable : ANSI retiré, `\\r` retirés (CRLF), autres caractères de contrôle retirés
    sauf la tabulation et le saut de ligne."""
    return _CONTROL_RE.sub("", strip_ansi(text))


def read_preview(path: str) -> PreviewData:
    """Lit un fichier pour l'aperçu (taille, binaire, UTF-8 avec remplacement)."""
    try:
        st = os.stat(path)
    except OSError as exc:
        return PreviewData(kind="error", message=tr("Lecture impossible : {error}", error=str(exc)))
    if not stat.S_ISREG(st.st_mode):
        return PreviewData(
            kind="error",
            message=tr("Lecture impossible : {error}", error=tr("ce n'est pas un fichier ordinaire")),
        )
    if st.st_size > MAX_PREVIEW_BYTES:
        return PreviewData(
            kind="too_large",
            size=st.st_size,
            message=tr("Fichier trop gros pour l'aperçu ({size})", size=format_size(st.st_size)),
        )
    try:
        with open(path, "rb") as fh:
            data = fh.read(MAX_PREVIEW_BYTES + 1)
    except OSError as exc:
        return PreviewData(kind="error", message=tr("Lecture impossible : {error}", error=str(exc)))
    if len(data) > MAX_PREVIEW_BYTES:
        return PreviewData(
            kind="too_large",
            size=len(data),
            message=tr("Fichier trop gros pour l'aperçu ({size})", size=format_size(len(data))),
        )
    if b"\x00" in data[:BINARY_PROBE_BYTES]:
        return PreviewData(kind="binary", message=tr("Fichier binaire : pas d'aperçu"))
    text = clean_preview_text(data.decode("utf-8", errors="replace"))
    return PreviewData(
        kind="text",
        text=text,
        is_markdown=is_markdown_path(path),
        mtime_ns=st.st_mtime_ns,
        size=len(data),
    )
