"""Accès à git par sa ligne de commande (aucune bibliothèque requise).

Toutes les méthodes sont bloquantes : l'interface les appelle depuis un thread
(voir util.run_async). Les lectures passent GIT_OPTIONAL_LOCKS=0 pour ne jamais
prendre le verrou de l'index pendant que l'utilisateur (ou Claude) lance git.
"""

import os
import selectors
import signal
import time
import stat
import subprocess
import threading
from dataclasses import dataclass, field
from functools import cached_property

from ..i18n import N_, tr

NETWORK_TIMEOUT = 180
MAX_OUTPUT_CHARS = 3_000_000


class GitError(Exception):
    pass


def _git_env():
    env = dict(os.environ)
    for key in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"):
        env.pop(key, None)
    env.update(
        GIT_OPTIONAL_LOCKS="0",
        GIT_TERMINAL_PROMPT="0",  # échoue au lieu d'attendre un mot de passe
        GIT_PAGER="cat",
        PAGER="cat",
        GIT_EDITOR="true",
        GIT_MERGE_AUTOEDIT="no",
    )
    return env


def _read_preview(proc, timeout, limit):
    """Vider les deux tubes sans garder en mémoire le diff complet."""
    deadline = time.monotonic() + timeout
    stdout, stderr = bytearray(), bytearray()
    with selectors.DefaultSelector() as pipes:
        # Quatre octets par caractère UTF-8 au plus et un caractère témoin.
        pipes.register(proc.stdout, selectors.EVENT_READ, (stdout, 4 * (limit + 1)))
        pipes.register(proc.stderr, selectors.EVENT_READ, (stderr, MAX_OUTPUT_CHARS))
        while pipes.get_map():
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise subprocess.TimeoutExpired(proc.args, timeout)
            for key, _ in pipes.select(remaining):
                chunk = os.read(key.fd, 65536)
                if not chunk:
                    pipes.unregister(key.fileobj)
                    key.fileobj.close()
                    continue
                target, cap = key.data
                target.extend(chunk[:cap - len(target)])
    proc.wait(timeout=max(0, deadline - time.monotonic()))
    return bytes(stdout), bytes(stderr)


def run_git(args, cwd, input=None, timeout=30, check=True, preview_limit=None):
    cmd = ["git", "-c", "core.quotepath=off", "-c", "color.ui=false"]
    # Un nom de fichier du statut peut contenir * ou commencer par :.
    if args[0] in ("add", "reset", "rm", "checkout", "clean", "diff") and "--" in args:
        cmd.append("--literal-pathspecs")
    cmd.extend(args)
    try:
        proc = subprocess.Popen(
            cmd,
            cwd=cwd,
            stdin=subprocess.DEVNULL if input is None else subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=_git_env(),
            # Pas de terminal de contrôle : ssh/gpg ne peuvent pas bloquer en
            # attendant une saisie dans le terminal qui a lancé Sidetty, et
            # os.killpg permet de tuer tout le groupe au délai dépassé.
            start_new_session=True,
        )
    except OSError as exc:
        raise GitError(tr("Impossible de lancer git dans {cwd} : {err}", cwd=cwd, err=exc.strerror)) from None
    try:
        if preview_limit is not None and input is None:
            stdout, stderr = _read_preview(proc, timeout, preview_limit)
        else:
            stdout, stderr = proc.communicate(input=input, timeout=timeout)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError, OSError):
            proc.kill()
        for pipe in (proc.stdin, proc.stdout, proc.stderr):
            if pipe is not None:
                try:
                    pipe.close()
                except OSError:
                    pass
        proc.wait()
        raise GitError(tr("{label} : délai dépassé ({secs} s).", label=f"git {args[0]}", secs=timeout)) from None
    result = subprocess.CompletedProcess(cmd, proc.returncode, stdout, stderr)
    if check and result.returncode != 0:
        message = (result.stderr or result.stdout).decode("utf-8", "replace").strip()
        raise GitError(message or tr("git {what} a échoué (code {code}).", what=args[0], code=result.returncode))
    return result


def _decode(data):
    return data.decode("utf-8", "surrogateescape")


# --------------------------------------------------------------------------- #
# Modèles
# --------------------------------------------------------------------------- #

STATUS_LABELS = {
    "M": N_("modifié"),
    "A": N_("ajouté"),
    "D": N_("supprimé"),
    "R": N_("renommé"),
    "C": N_("copié"),
    "T": N_("type modifié"),
    "U": N_("non suivi"),
    "!": N_("en conflit"),
}


@dataclass
class Change:
    path: str
    code: str  # M A D R C T U (non suivi) ! (conflit)
    group: str  # staged | unstaged | untracked | conflict
    orig_path: str | None = None
    conflict_kind: str = ""

    @property
    def paths(self):
        return [self.path] + ([self.orig_path] if self.orig_path else [])

    @property
    def label(self):
        if self.group == "conflict":
            kind = self.conflict_kind
            return tr("en conflit ({kind})", kind=tr(kind))
        label = STATUS_LABELS.get(self.code)
        return tr(label) if label is not None else self.code


@dataclass
class Status:
    branch: str | None = None
    oid: str | None = None
    upstream: str | None = None
    ahead: int = 0
    behind: int = 0
    stash_count: int = 0
    staged: list = field(default_factory=list)
    unstaged: list = field(default_factory=list)
    untracked: list = field(default_factory=list)
    conflicts: list = field(default_factory=list)
    operation: str | None = None
    remotes: list = field(default_factory=list)
    refs_sig: int = 0

    @property
    def detached(self):
        return self.branch is None

    @property
    def initial(self):
        return self.oid is None

    @property
    def has_changes(self):
        return bool(self.staged or self.unstaged or self.untracked or self.conflicts)

    @cached_property
    def total(self):
        paths = {c.path for group in (self.staged, self.unstaged, self.untracked, self.conflicts) for c in group}
        return len(paths)

    def changes_signature(self):
        groups = (self.conflicts, self.staged, self.unstaged, self.untracked)
        return tuple((c.group, c.code, c.path, c.orig_path) for g in groups for c in g)


@dataclass
class Branch:
    name: str
    remote: bool
    current: bool
    upstream: str | None
    merged: bool
    date: int
    subject: str
    worktree_path: str | None = None


@dataclass
class LocalBranch:
    """Branche locale d'un dépôt, pour la liste des projets : `current` si c'est celle du dossier
    du dépôt, `worktree_path` si un autre dossier (un worktree) l'a ouverte."""

    name: str
    current: bool
    worktree_path: str | None
    date: int


def parse_local_branches(output, repo_root=None):
    """Lit `git for-each-ref --format=%(refname)%00%(HEAD)%00%(worktreepath)%00%(committerdate:unix)
    refs/heads` (voir `LOCAL_BRANCHES_FORMAT`). Le nom vient de `refname` sans `refs/heads/` : la
    forme courte de git ajouterait `heads/` quand un tag porte le même nom. Le dossier du dépôt
    lui-même (`repo_root`) n'est pas un worktree de la branche courante. Même lecture dans
    tui/src/git/mod.rs (`tests/fixtures/branches/cases.toml`)."""
    if isinstance(output, bytes):
        output = output.decode("utf-8", "surrogateescape")
    root = os.path.realpath(repo_root) if repo_root else None
    result = []
    for line in output.split("\n"):
        parts = line.split("\0")
        if len(parts) < 4 or not parts[0].startswith("refs/heads/"):
            continue
        name = parts[0][len("refs/heads/") :]
        if not name:
            continue
        current = parts[1] == "*"
        wt_path = parts[2] or None
        if wt_path is not None and (current or (root is not None and os.path.realpath(wt_path) == root)):
            wt_path = None
        try:
            date = int(parts[3] or 0)
        except ValueError:
            date = 0
        result.append(LocalBranch(name=name, current=current, worktree_path=wt_path, date=date))
    return result


LOCAL_BRANCHES_FORMAT = "%(refname)%00%(HEAD)%00%(worktreepath)%00%(committerdate:unix)"

# Caractères qui changent le sens de lecture ou contrôlent le terminal : un nom de branche qui en
# contient pourrait se faire passer pour un autre à l'écran.
_UNSAFE_DISPLAY = frozenset(
    [chr(c) for c in range(0x20)]
    + [chr(c) for c in range(0x7F, 0xA0)]
    + ["\u061c", "\u200e", "\u200f"]
    + [chr(c) for c in range(0x202A, 0x202F)]
    + [chr(c) for c in range(0x2066, 0x206A)]
)


def display_ref(name):
    """Nom de branche affichable : caractères de contrôle et de sens de lecture remplacés par �.
    Même règle dans tui/src/git/mod.rs (`tests/fixtures/branches/cases.toml`)."""
    if isinstance(name, bytes):
        name = name.decode("utf-8", "replace")
    try:
        name.encode("utf-8")
    except UnicodeEncodeError:
        name = name.encode("utf-8", "surrogateescape").decode("utf-8", "replace")
    return "".join("\ufffd" if ch in _UNSAFE_DISPLAY else ch for ch in name)


@dataclass
class Commit:
    sha: str
    parents: list
    author: str
    email: str
    date: int
    refs: list  # [(type, nom)] avec type dans head|branch|remote|tag
    subject: str


# --------------------------------------------------------------------------- #
# Analyse
# --------------------------------------------------------------------------- #

CONFLICT_KINDS = {
    "UU": N_("modifié des deux côtés"),
    "AA": N_("ajouté des deux côtés"),
    "DD": N_("supprimé des deux côtés"),
    "AU": N_("ajouté par nous"),
    "UA": N_("ajouté par eux"),
    "DU": N_("supprimé par nous"),
    "UD": N_("supprimé par eux"),
}


def parse_status(data):
    st = Status()
    parts = data.split(b"\0")
    i = 0
    while i < len(parts):
        raw = parts[i]
        i += 1
        if not raw:
            continue
        rec = _decode(raw)
        kind = rec[0]
        if kind == "#":
            key, _, value = rec[2:].partition(" ")
            if key == "branch.oid":
                st.oid = None if value == "(initial)" else value
            elif key == "branch.head":
                st.branch = None if value == "(detached)" else value
            elif key == "branch.upstream":
                st.upstream = value
            elif key == "branch.ab":
                ab = value.split()
                if len(ab) >= 2:
                    try:
                        st.ahead, st.behind = int(ab[0]), abs(int(ab[1]))
                    except ValueError:
                        pass
            elif key == "stash":
                try:
                    st.stash_count = int(value)
                except ValueError:
                    pass
        elif kind in "12":
            n = 9 if kind == "1" else 10
            fields = rec.split(" ", n - 1)
            if len(fields) < n or len(fields[1]) < 2:
                continue
            xy, path = fields[1], fields[-1]
            orig = None
            if kind == "2":
                orig = _decode(parts[i]) if i < len(parts) else None
                i += 1
            x, y = xy[0], xy[1]
            if x != ".":
                st.staged.append(Change(path, x, "staged", orig if x in "RC" else None))
            if y != ".":
                st.unstaged.append(Change(path, y, "unstaged"))
        elif kind == "u":
            fields = rec.split(" ", 10)
            if len(fields) < 11:
                continue
            xy = fields[1]
            st.conflicts.append(Change(fields[-1], "!", "conflict", conflict_kind=CONFLICT_KINDS.get(xy, xy)))
        elif kind == "?":
            if rec.startswith("? ") and len(rec) > 2:
                st.untracked.append(Change(rec[2:], "U", "untracked"))
    for group in (st.staged, st.unstaged, st.untracked, st.conflicts):
        group.sort(key=lambda c: c.path.lower())
    return st


def parse_decorations(text):
    refs = []
    if not text:
        return refs
    for item in text.split(", "):
        item = item.strip()
        if item.startswith("HEAD -> "):
            name = item[len("HEAD -> "):]
            refs.append(("head", name.removeprefix("refs/heads/")))
        elif item == "HEAD":
            refs.append(("head", "HEAD"))
        elif item.startswith("tag: "):
            refs.append(("tag", item[5:].removeprefix("refs/tags/")))
        elif item.startswith("refs/heads/"):
            refs.append(("branch", item[len("refs/heads/"):]))
        elif item.startswith("refs/remotes/"):
            name = item[len("refs/remotes/"):]
            if not name.endswith("/HEAD"):
                refs.append(("remote", name))
    return refs


_LOG_FORMAT = "%H%x00%P%x00%an%x00%ae%x00%at%x00%D%x00%s%x1e"


def _parse_commit_record(record):
    record = record.strip("\n")
    if not record:
        return None
    parts = record.split("\0")
    if len(parts) < 7:
        return None
    sha, parents, author, email, date, deco, subject = parts[:7]
    return Commit(
        sha=sha,
        parents=parents.split(),
        author=author,
        email=email,
        date=int(date or 0),
        refs=parse_decorations(deco),
        subject=subject,
    )


# --------------------------------------------------------------------------- #
# Dépôt
# --------------------------------------------------------------------------- #


class Repo:
    def __init__(self, path):
        self.path = os.path.abspath(path)
        self.root = None
        self.git_dir = None
        self.worktree_of = None
        self.discovered = False
        self.lock = threading.Lock()  # sérialise les opérations qui écrivent

    @property
    def is_repo(self):
        return self.root is not None

    def discover(self):
        try:
            out = run_git(["rev-parse", "--show-toplevel", "--absolute-git-dir"], self.path, timeout=10)
            lines = _decode(out.stdout).splitlines()
            self.root, self.git_dir = lines[0], lines[1]
            from . import worktree as worktree_mod
            main_repo = worktree_mod.detect_main_repo(self.root)
            self.worktree_of = os.path.realpath(main_repo) if main_repo else None
        except (GitError, IndexError):
            self.root = self.git_dir = self.worktree_of = None
        self.discovered = True
        return self.is_repo

    def git(self, *args, input=None, timeout=30, check=True, preview_limit=None):
        if isinstance(input, str):
            input = input.encode("utf-8")
        proc = run_git(list(args), self.root or self.path, input=input, timeout=timeout, check=check, preview_limit=preview_limit)
        return _decode(proc.stdout)

    # -- état ---------------------------------------------------------------- #

    def status(self):
        proc = run_git(
            ["status", "--porcelain=v2", "--branch", "--show-stash", "-z", "--untracked-files=all"],
            self.root,
            timeout=60,
        )
        st = parse_status(proc.stdout)
        st.operation = self.operation()
        st.remotes = self.remotes()
        refs = run_git(["for-each-ref", "--format=%(objectname) %(refname)"], self.root, check=False)
        st.refs_sig = hash(refs.stdout)
        return st

    def operation(self):
        g = self.git_dir or ""
        exists = lambda name: os.path.exists(os.path.join(g, name))  # noqa: E731
        if exists("rebase-merge") or exists("rebase-apply"):
            return "rebase"
        if exists("MERGE_HEAD"):
            return "merge"
        if exists("CHERRY_PICK_HEAD"):
            return "cherry-pick"
        if exists("REVERT_HEAD"):
            return "revert"
        return None

    def remotes(self):
        return self.git("remote", check=False).split()

    def has_head(self):
        return run_git(["rev-parse", "--verify", "-q", "HEAD"], self.root, check=False).returncode == 0

    # -- index ----------------------------------------------------------------- #

    def stage(self, paths):
        if not paths:
            return
        self.git("add", "-A", "--", *paths)

    def unstage(self, paths):
        if not paths:
            return
        if self.has_head():
            self.git("reset", "-q", "HEAD", "--", *paths)
        else:
            self.git("rm", "--cached", "-r", "-q", "--", *paths)

    def stage_all(self):
        self.git("add", "-A")

    def unstage_all(self):
        if self.has_head():
            self.git("reset", "-q")
        else:
            self.git("rm", "--cached", "-r", "-q", ".")

    def discard(self, changes):
        tracked = [c.path for c in changes if c.group == "unstaged"]
        untracked = [c.path for c in changes if c.group == "untracked"]
        # Avec un chemin explicite, git clean peut supprimer tout un dossier
        # même sans -d. Vérifier la sélection entière avant le premier checkout.
        for path in tracked + untracked:
            try:
                info = os.lstat(os.path.join(self.root, path))
            except FileNotFoundError:
                continue  # fichier suivi supprimé à restaurer
            except OSError as exc:
                raise GitError(str(exc)) from exc
            if stat.S_ISDIR(info.st_mode):
                raise GitError(tr("Annulation refusée, « {path} » est un dossier. Actualise le dépôt.", path=path))
        if tracked:
            self.git("checkout", "--", *tracked)
        if untracked:
            self.git("clean", "-f", "-q", "--", *untracked)

    # -- commit ---------------------------------------------------------------- #

    def commit(self, message, amend=False, stage_all=False):
        if stage_all:
            self.stage_all()
        args = ["commit", "--cleanup=strip"]
        if amend:
            args.append("--amend")
        if message.strip():
            return self.git(*args, "-F", "-", input=message, timeout=300)
        if amend:
            return self.git(*args, "--no-edit", timeout=300)
        raise GitError(tr("Le message de commit est vide."))

    def recent_subjects(self, count=12):
        if not self.has_head():
            return []
        return [s for s in self.git("log", f"-n{count}", "--format=%s", check=False).splitlines() if s]

    # -- réseau ---------------------------------------------------------------- #

    def default_remote(self):
        remotes = self.remotes()
        if not remotes:
            return None
        return "origin" if "origin" in remotes else remotes[0]

    def fetch(self):
        return self.git("fetch", "--all", "--prune", timeout=NETWORK_TIMEOUT)

    def pull(self):
        return self.git("pull", timeout=NETWORK_TIMEOUT)

    def push(self):
        st = self.status()
        if st.detached:
            raise GitError(tr("HEAD détachée : place-toi sur une branche avant de pousser."))
        if st.upstream:
            return self.git("push", timeout=NETWORK_TIMEOUT)
        remote = self.default_remote()
        if not remote:
            raise GitError(tr("Aucun dépôt distant configuré (git remote add origin <url>)."))
        # Référence complète : un nom comme `+wip` serait sinon lu comme la poussée forcée de `wip`.
        refspec = f"refs/heads/{st.branch}:refs/heads/{st.branch}"
        return self.git("push", "-u", "--", remote, refspec, timeout=NETWORK_TIMEOUT)

    def sync(self):
        st = self.status()
        if st.upstream and st.behind:
            self.pull()
            st = self.status()
        if not st.upstream or st.ahead:
            self.push()

    # -- remise (stash) ------------------------------------------------------ #

    def stash(self):
        return self.git("stash", "push", "--include-untracked")

    def stash_pop(self):
        return self.git("stash", "pop")

    # -- branches ------------------------------------------------------------ #

    def branches(self):
        # Le nom vient de `refname` sans `refs/heads/` (ou `refs/remotes/`) : `refname:short`
        # donnerait `heads/v1.0` pour une branche qui a le nom d'une étiquette.
        fmt = "%(refname)%00%(HEAD)%00%(upstream:short)%00%(committerdate:unix)%00%(contents:subject)%00%(worktreepath)"
        out = self.git("for-each-ref", "--sort=-committerdate", f"--format={fmt}", "refs/heads", "refs/remotes")
        merged = set()
        if self.has_head():
            merged = set(self.git("for-each-ref", "--merged=HEAD", "--format=%(refname)", "refs/heads", check=False).split())
        result = []
        for line in out.splitlines():
            parts = line.split("\0")
            if len(parts) < 5:
                continue
            full, head, upstream, date, subject = parts[:5]
            wt_path = parts[5] if len(parts) >= 6 and parts[5] else None
            if full.startswith("refs/remotes/") and full.endswith("/HEAD"):
                continue
            if full.startswith("refs/heads/"):
                name, remote = full[len("refs/heads/"):], False
            elif full.startswith("refs/remotes/"):
                name, remote = full[len("refs/remotes/"):], True
            else:
                continue
            result.append(
                Branch(
                    name=name,
                    remote=remote,
                    current=head == "*",
                    upstream=upstream or None,
                    merged=full in merged,
                    date=int(date or 0),
                    subject=subject,
                    worktree_path=wt_path,
                )
            )
        return result

    def local_branches(self):
        """Branches locales, les plus récentes d'abord (voir `parse_local_branches`)."""
        out = run_git(
            ["for-each-ref", "--sort=-committerdate", f"--format={LOCAL_BRANCHES_FORMAT}", "refs/heads"],
            self.root,
            check=True,
        )
        return parse_local_branches(out.stdout, self.root)

    # Les noms de branche passent après `--` : une branche créée par `git update-ref` peut
    # s'appeler `--orphan=x`, que git lirait sinon comme une option.
    def switch(self, name):
        self.git("switch", "--", name)

    def switch_remote(self, remote_branch):
        local = remote_branch.split("/", 1)[1] if "/" in remote_branch else remote_branch
        exists = run_git(["rev-parse", "--verify", "-q", f"refs/heads/{local}"], self.root, check=False).returncode == 0
        if exists:
            self.git("switch", "--", local)
        else:
            # `-c` et `--track` prennent leur valeur telle quelle ; git refuse un nom invalide.
            self.git("switch", "-c", local, "--track", remote_branch)

    def create_branch(self, name):
        self.git("switch", "-c", name)

    def delete_branch(self, name):
        self.git("branch", "-d", "--", name)

    def merge(self, name, remote=False):
        """Fusionne la branche locale `name`, ou la branche distante `name` (`origin/x`) si `remote`.
        Référence complète : une étiquette du même nom passerait sinon avant la branche."""
        full = f"refs/remotes/{name}" if remote else f"refs/heads/{name}"
        return self.git("merge", "--no-edit", "--", full, timeout=120)

    def abort_operation(self, operation):
        self.git(operation, "--abort")

    def continue_operation(self, operation):
        self.git("-c", "core.editor=true", operation, "--continue", timeout=120)

    def init(self):
        run_git(["init"], self.path)
        self.discover()

    # -- historique ---------------------------------------------------------- #

    def log(self, limit=300, all_branches=False, with_upstream=True):
        args = ["log", "--topo-order", f"--max-count={limit}", "--decorate=full", f"--format={_LOG_FORMAT}"]
        if all_branches:
            args += ["--branches", "--remotes", "--tags", "HEAD"]
        else:
            args.append("HEAD")
            if with_upstream:
                args.append("@{upstream}")
        args.append("--")
        proc = run_git(args, self.root, check=False, timeout=60)
        if proc.returncode != 0:
            if not all_branches and with_upstream:
                return self.log(limit, all_branches=False, with_upstream=False)
            return []
        commits = []
        for record in _decode(proc.stdout).split("\x1e"):
            commit = _parse_commit_record(record)
            if commit is not None:
                commits.append(commit)
        return commits

    def lookup_commit(self, sha):
        """Vérifie qu'un identifiant désigne un commit du dépôt et renvoie l'objet Commit."""
        if not self.is_repo:
            return None
        verify = run_git(["rev-parse", "--verify", "--quiet", f"{sha}^{{commit}}"], self.root, check=False, timeout=10)
        if verify.returncode != 0:
            return None
        full_sha = _decode(verify.stdout).strip()
        if not full_sha:
            return None
        out = run_git(
            ["log", "-1", "--decorate=full", f"--format={_LOG_FORMAT}", full_sha, "--"],
            self.root,
            check=False,
            timeout=10,
        )
        if out.returncode != 0:
            return None
        for record in _decode(out.stdout).split("\x1e"):
            commit = _parse_commit_record(record)
            if commit is not None:
                return commit
        return None

    # -- diffs --------------------------------------------------------------- #

    @staticmethod
    def _limit(text):
        if len(text) > MAX_OUTPUT_CHARS:
            return text[:MAX_OUTPUT_CHARS] + "\n\n" + tr("… (diff tronqué : trop volumineux)") + "\n"
        return text

    def diff_change(self, change):
        if change.group == "untracked":
            full = os.path.join(self.root, change.path)
            try:
                st = os.lstat(full)
            except OSError:
                st = None
            if st is not None:
                if not (stat.S_ISREG(st.st_mode) or stat.S_ISLNK(st.st_mode)):
                    return tr("(aucune différence de contenu : changement de mode ou de type)") + "\n"
                if stat.S_ISREG(st.st_mode) and st.st_size > MAX_OUTPUT_CHARS:
                    return tr("Fichier non suivi trop volumineux pour l'aperçu ({size} Kio).", size=st.st_size // 1024) + "\n"
            out = self.git("diff", "--no-index", "--no-color", "--no-ext-diff", "--", "/dev/null", change.path, check=False, preview_limit=MAX_OUTPUT_CHARS)
            return self._limit(out) or tr("(fichier vide)") + "\n"
        args = ["diff", "--no-color", "--no-ext-diff", "-M"]
        if change.group == "staged":
            args.append("--cached")
        out = self.git(*args, "--", *change.paths, preview_limit=MAX_OUTPUT_CHARS)
        return self._limit(out) or tr("(aucune différence de contenu : changement de mode ou de type)") + "\n"

    def show_commit(self, sha):
        # Libellés déjà alignés dans chaque langue (« Auteur  : » / « Author:  »).
        fmt = f"commit %H%n{tr('Parents : ')}%P%n{tr('Auteur  : ')}%an <%ae>%n{tr('Date    : ')}%ad%n%n%B"
        date_fmt = tr("%d/%m/%Y %H:%M")
        out = self.git(
            "show", "--no-color", "--no-ext-diff", "-M", "--patch-with-stat",
            "--diff-merges=first-parent", f"--date=format:{date_fmt}",
            f"--format={fmt}", sha, "--", preview_limit=MAX_OUTPUT_CHARS,
        )
        return self._limit(out)

    def diff_for_message(self, limit=60_000):
        """Le diff à décrire : l'index s'il contient quelque chose, sinon tout."""
        diff = self.git("diff", "--cached", "--no-color", "--no-ext-diff", "--stat", "--patch", preview_limit=limit)
        if not diff.strip():
            base = ["HEAD"] if self.has_head() else []
            diff = self.git("diff", "--no-color", "--no-ext-diff", "--stat", "--patch", *base, check=False, preview_limit=limit)
            untracked = self.git("ls-files", "--others", "--exclude-standard", preview_limit=limit)
            if untracked.strip():
                diff += "\n" + tr("Nouveaux fichiers non suivis :") + "\n" + untracked
        if len(diff) > limit:
            diff = diff[:limit] + "\n" + tr("… (diff tronqué)") + "\n"
        return diff
