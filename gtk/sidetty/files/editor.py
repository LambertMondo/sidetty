"""Ouverture d'un fichier dans l'éditeur de l'utilisateur (nano par défaut, sinon Helix).

Bibliothèque standard uniquement, sans dépendance à GTK/gi. Même logique que
`tui/src/files/editor.rs`, vérifiée sur les mêmes données (`tests/fixtures/editor/cases.toml`).
"""

from __future__ import annotations

from collections.abc import Callable, Sequence
from dataclasses import dataclass
import hashlib
import http.client
import os
from pathlib import Path
import shlex
import shutil
import stat
import tarfile
import tempfile
import threading
import urllib.request

from ..i18n import tr

_SAFE_SHELL_EXTRA = frozenset("_+:,./-")
_REUSE_UNSAFE = frozenset("'\"\\%#|`*?[]${};")


@dataclass(frozen=True)
class Target:
    """Une cible à ouvrir : chemin absolu, ligne et colonne facultatives (à partir de 1)."""

    file: str
    line: int | None = None
    col: int | None = None


def _program_name(editor: Sequence[str]) -> str:
    """Nom de base du programme (`/usr/bin/hx` → `hx`)."""
    if not editor:
        return ""
    return editor[0].rsplit("/", 1)[-1]


def _is_helix(name: str) -> bool:
    return name in ("hx", "helix")


def _is_template(editor: Sequence[str]) -> bool:
    return any("{file}" in arg for arg in editor)


def _is_exec(path: str) -> bool:
    try:
        st = os.stat(path)
    except OSError:
        return False
    return stat.S_ISREG(st.st_mode) and bool(st.st_mode & 0o111)


def in_path(program: str) -> bool:
    """Vrai si `program` est exécutable : chemin donné tel quel, sinon cherché dans le `PATH`."""
    if not program:
        return False
    if "/" in program:
        return _is_exec(program)
    path_env = os.environ.get("PATH")
    if not path_env:
        return False
    for directory in path_env.split(os.pathsep):
        if _is_exec(os.path.join(directory or ".", program)):
            return True
    return False


def _explicit_editor(
    config: Sequence[str] | None,
    visual: str | None = None,
    env_editor: str | None = None,
) -> list[str] | None:
    if config:
        return list(config)
    for var in (visual, env_editor):
        if not var:
            continue
        try:
            argv = shlex.split(var)
        except ValueError:
            continue
        if argv:
            return argv
    return None


def resolve(
    config: Sequence[str] | None,
    visual: str | None = None,
    env_editor: str | None = None,
    in_path_fn: Callable[[str], bool] | None = None,
) -> list[str] | None:
    """Éditeur à utiliser : réglage `editor`, puis `$VISUAL`, puis `$EDITOR`, puis `nano` ou Helix dans le `PATH`."""
    explicit = _explicit_editor(config, visual, env_editor)
    if explicit is not None:
        return explicit
    check = in_path_fn if in_path_fn is not None else in_path
    for name in ("nano", "hx", "helix"):
        if check(name):
            return [name]
    return None


def resolve_with_managed(
    config: Sequence[str] | None,
    visual: str | None,
    env_editor: str | None,
    managed: str | None,
    in_path_fn: Callable[[str], bool] | None = None,
) -> list[str] | None:
    """Résout l'éditeur en tenant compte du Helix téléchargé par sidetty :
    un réglage explicite (`editor`, `$VISUAL`, `$EDITOR`) reste prioritaire ; sans réglage,
    un Helix déjà installé par sidetty passe avant `nano` (un Helix du `PATH` restant prioritaire)."""
    check = in_path_fn if in_path_fn is not None else in_path
    explicit = _explicit_editor(config, visual, env_editor)
    if explicit is not None:
        return with_managed_helix(explicit, managed, check)
    if managed is not None:
        for name in ("hx", "helix"):
            if check(name):
                return [name]
        return [managed]
    return resolve(None, None, None, check)


def resolve_from_env(config: Sequence[str] | None) -> list[str] | None:
    """Éditeur résolu avec l'environnement réel du processus, Helix téléchargé par sidetty compris."""
    return resolve_with_managed(
        config,
        os.environ.get("VISUAL"),
        os.environ.get("EDITOR"),
        managed_hx_from_env(),
        in_path,
    )


# ------------------------------------------------------------------ #
# Helix téléchargé par sidetty
# ------------------------------------------------------------------ #

# Version de Helix que sidetty télécharge (archive officielle, empreinte vérifiée).
HELIX_VERSION = "25.07.1"
# Taille approximative du téléchargement, pour prévenir l'utilisateur.
HELIX_DOWNLOAD_MB = 17

_X86_64 = ("x86_64", "3f08e63ecd388fff657ad39722f88bb03dcf326f1f2da2700d99e1dc40ab2e8b", 16_636_076)
_AARCH64 = ("aarch64", "ce23fa8d395e633e3e54c052012f11965d91d8d5c2bfa659685f50430b4f8175", 15_607_936)
_HELIX_ASSETS = {"x86_64": _X86_64, "amd64": _X86_64, "aarch64": _AARCH64, "arm64": _AARCH64}


def helix_asset(arch: str) -> tuple[str, str, int] | None:
    """Archive officielle de Helix pour l'architecture (`platform.machine()`) : nom, empreinte
    SHA-256 et taille en octets (pour la barre de progression). `None` pour une machine sans
    version officielle."""
    found = _HELIX_ASSETS.get(arch)
    if found is None:
        return None
    name, sha256, size = found
    return (f"helix-{HELIX_VERSION}-{name}-linux.tar.xz", sha256, size)


def helix_url(asset: str) -> str:
    """Adresse de téléchargement d'une archive de Helix."""
    return f"https://github.com/helix-editor/helix/releases/download/{HELIX_VERSION}/{asset}"


def managed_helix_dir(data_home: str | None, home: str) -> str:
    """Dossier de Helix installé par sidetty : `$XDG_DATA_HOME/sidetty/helix/<version>`, sinon
    `~/.local/share/sidetty/helix/<version>`. Helix y trouve son dossier `runtime` à côté de `hx`."""
    base = data_home if data_home and data_home.startswith("/") else os.path.join(home, ".local", "share")
    return os.path.join(base, "sidetty", "helix", HELIX_VERSION)


def managed_hx_from_env() -> str | None:
    """`hx` installé par sidetty, s'il est là."""
    home = os.environ.get("HOME")
    if not home:
        return None
    hx = os.path.join(managed_helix_dir(os.environ.get("XDG_DATA_HOME"), home), "hx")
    return hx if in_path(hx) else None


def with_managed_helix(
    resolved: list[str] | None,
    managed: str | None,
    in_path_fn: Callable[[str], bool],
) -> list[str] | None:
    """Branche le Helix de sidetty (`managed`) : il remplace un `hx`/`helix` introuvable dans le
    PATH, et sert d'éditeur quand aucun autre n'est trouvé."""
    if managed is None:
        return resolved
    if resolved is None:
        return [managed]
    argv = list(resolved)
    if argv and argv[0] in ("hx", "helix") and not in_path_fn(argv[0]):
        argv[0] = managed
    return argv


def helix_available() -> bool:
    """Vrai si Helix est utilisable : dans le PATH, ou téléchargé par sidetty."""
    return in_path("hx") or in_path("helix") or managed_hx_from_env() is not None


_HELIX_INSTALL_LOCK = threading.Lock()


class DownloadCancelled(OSError):
    """Téléchargement de Helix arrêté à la demande de l'utilisateur."""


def download_helix(
    arch: str,
    progress: Callable[..., None] | None = None,
    cancel: threading.Event | None = None,
) -> str:
    """Télécharge l'archive officielle de Helix, vérifie son empreinte, puis l'installe dans
    `managed_helix_dir` ; renvoie le chemin de `hx`. `progress` reçoit chaque étape :
    `("download", reçus, total)`, `("verify",)`, `("install",)` ; `cancel` posé arrête le
    téléchargement (`DownloadCancelled`). Appel bloquant : à lancer hors du fil de l'interface.
    Lève `OSError` avec un message clair en cas d'échec."""
    found = helix_asset(arch)
    if found is None:
        raise OSError(tr("Pas de version officielle de Helix pour cette machine ({arch})", arch=arch))
    asset, sha256, total = found
    report = progress or (lambda *_args: None)
    data_home = os.environ.get("XDG_DATA_HOME")
    home = os.environ.get("HOME")
    if not (data_home and data_home.startswith("/")) and not home:
        raise OSError("HOME")
    final_dir = managed_helix_dir(data_home, home or "")
    root = os.path.dirname(final_dir)
    os.makedirs(root, exist_ok=True)
    tmp = tempfile.mkdtemp(prefix=f".download-{os.getpid()}-", dir=root)

    def check_cancel():
        if cancel is not None and cancel.is_set():
            raise DownloadCancelled(tr("Téléchargement de Helix annulé."))

    try:
        archive = os.path.join(tmp, asset)
        report("download", 0, total)
        try:
            with urllib.request.urlopen(helix_url(asset), timeout=30) as resp, open(archive, "wb") as out:
                done = 0
                while True:
                    check_cancel()
                    chunk = resp.read(1 << 16)
                    if not chunk:
                        break
                    out.write(chunk)
                    done += len(chunk)
                    report("download", min(done, total), total)
        except DownloadCancelled:
            raise
        except (OSError, http.client.HTTPException) as exc:
            raise OSError(tr("Téléchargement de Helix impossible : vérifie ta connexion.")) from exc
        report("verify")
        digest = hashlib.sha256()
        with open(archive, "rb") as handle:
            for chunk in iter(lambda: handle.read(1 << 20), b""):
                digest.update(chunk)
        if digest.hexdigest() != sha256:
            raise OSError(tr("Helix téléchargé ne correspond pas à l'archive officielle : fichier rejeté."))
        check_cancel()
        report("install")
        top = os.path.join(tmp, asset.removesuffix(".tar.xz"))
        try:
            with tarfile.open(archive, "r:xz") as tar:
                tar.extractall(tmp, filter="data")
        except (tarfile.TarError, OSError) as exc:
            raise OSError(tr("Archive de Helix illisible : extraction impossible.")) from exc
        hx = os.path.join(top, "hx")
        if not os.path.isfile(hx):
            raise OSError(tr("Archive de Helix illisible : extraction impossible."))
        # S'assure que `hx` est exécutable, quels que soient les droits notés dans l'archive.
        os.chmod(hx, 0o755)
        with _HELIX_INSTALL_LOCK:
            check_cancel()
            shutil.rmtree(final_dir, ignore_errors=True)
            os.rename(top, final_dir)
        return os.path.join(final_dir, "hx")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


# ------------------------------------------------------------------ #
# Thème de Helix qui suit celui de sidetty
# ------------------------------------------------------------------ #

_HERE = Path(__file__).resolve().parents[1]  # le paquet sidetty
_THEME_CANDIDATES = [
    _HERE.parents[1] / "themes" / "helix.toml",  # dépôt : gtk/sidetty/ → racine/themes
    _HERE / "data" / "helix.toml",  # copie à côté du paquet
]

# Réglages passés au Helix de sidetty (`hx -c`) quand l'utilisateur n'a pas les siens.
HELIX_CONFIG = (
    "# Helix settings used when sidetty starts the Helix it downloaded and you have no\n"
    "# ~/.config/helix/config.toml. sidetty rewrites this file: put your own settings there instead.\n"
    'theme = "sidetty"\n'
    "\n"
    "[editor]\n"
    'popup-border = "all"\n'
)


def helix_theme() -> str | None:
    """Thème « sidetty » pour Helix (fichier partagé avec la version terminal)."""
    for path in _THEME_CANDIDATES:
        try:
            return path.read_text(encoding="utf-8")
        except OSError:
            continue
    return None


def with_helix_theme(argv: list[str], managed: str | None, user_config: bool) -> list[str]:
    """Ajoute `-c <réglages de sidetty>` à la commande quand elle lance le Helix de sidetty
    (`managed`, chemin de son `hx`) et que l'utilisateur n'a pas de configuration Helix à lui :
    Helix prend alors le thème « sidetty ». Sinon, la commande reste telle quelle."""
    if managed is None or user_config or not argv or argv[0] != managed:
        return list(argv)
    if any(arg in ("-c", "--config") or arg.startswith("--config=") for arg in argv[1:]):
        return list(argv)
    root = os.path.dirname(os.path.dirname(managed))
    return [argv[0], "-c", os.path.join(root, "config.toml"), *argv[1:]]


def user_helix_config(config_home: str | None, home: str) -> str:
    """Fichier de configuration de Helix de l'utilisateur (`$XDG_CONFIG_HOME/helix/config.toml`)."""
    base = config_home if config_home and config_home.startswith("/") else os.path.join(home, ".config")
    return os.path.join(base, "helix", "config.toml")


def _write_if_changed(path: str, content: str) -> None:
    try:
        with open(path, encoding="utf-8") as handle:
            if handle.read() == content:
                return
    except OSError:
        pass
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(content)


def apply_helix_theme(argv: list[str]) -> list[str]:
    """`with_helix_theme` avec l'environnement réel, en (ré)écrivant le thème et les réglages de
    sidetty à côté de son Helix. En cas d'échec d'écriture, Helix garde ses couleurs par défaut."""
    managed = managed_hx_from_env()
    if managed is None:
        return list(argv)
    home = os.environ.get("HOME", "")
    user_config = os.path.isfile(user_helix_config(os.environ.get("XDG_CONFIG_HOME"), home))
    themed = with_helix_theme(argv, managed, user_config)
    theme = helix_theme()
    if len(themed) == len(argv) or theme is None:
        return list(argv)
    try:
        _write_if_changed(os.path.join(os.path.dirname(managed), "runtime", "themes", "sidetty.toml"), theme)
        _write_if_changed(themed[2], HELIX_CONFIG)
    except OSError:
        return list(argv)
    return themed


# ------------------------------------------------------------------ #
# Réglages confort pour nano et rappel de commandes des éditeurs
# ------------------------------------------------------------------ #


def user_nano_configs(config_home: str | None, home: str) -> list[str]:
    """Fichiers de configuration de nano de l'utilisateur (`~/.nanorc` et `$XDG_CONFIG_HOME/nano/nanorc`)."""
    base = config_home if config_home and config_home.startswith("/") else os.path.join(home, ".config")
    return [os.path.join(home, ".nanorc"), os.path.join(base, "nano", "nanorc")]


def with_nano_defaults(argv: list[str], user_config: bool) -> list[str]:
    """Ajoute `-l -m -i` (numéros de ligne, souris, indentation auto) quand la commande lance
    `nano` sans options et que l'utilisateur n'a pas de configuration nano à lui. Sans `-f`,
    `/etc/nanorc` reste lu : la coloration syntaxique du système reste active."""
    if user_config or len(argv) != 1 or _program_name(argv) != "nano":
        return list(argv)
    return [argv[0], "-l", "-m", "-i"]


def apply_nano_defaults(argv: list[str]) -> list[str]:
    """`with_nano_defaults` avec l'environnement réel."""
    if len(argv) != 1 or _program_name(argv) != "nano":
        return list(argv)
    home = os.environ.get("HOME", "")
    config_home = os.environ.get("XDG_CONFIG_HOME")
    if home:
        user_config = any(os.path.isfile(path) for path in user_nano_configs(config_home, home))
    elif config_home and config_home.startswith("/"):
        user_config = os.path.isfile(os.path.join(config_home, "nano", "nanorc"))
    else:
        user_config = False
    return with_nano_defaults(argv, user_config)


def has_nano_multibuffer(argv: Sequence[str]) -> bool:
    """Vrai si `argv` lance `nano` avec l'option `-F` / `--multibuffer`."""
    if _program_name(argv) != "nano":
        return False
    for arg in argv[1:]:
        if arg == "--":
            break
        if arg == "--multibuffer":
            return True
        if arg.startswith("-") and not arg.startswith("--") and len(arg) > 1:
            if arg[1] not in "CJQTXYfors" and "F" in arg[1:]:
                return True
    return False


def with_nano_multibuffer(argv: Sequence[str], reuse: bool) -> list[str]:
    """Ajoute `-F` (`--multibuffer`) à `nano` quand `editor_reuse` est actif, afin que `Ctrl+R`
    ouvre chaque fichier dans un nouvel espace sans jamais l'insérer dans le fichier en cours."""
    out = list(argv)
    if not reuse or _program_name(out) != "nano" or has_nano_multibuffer(out):
        return out
    return [out[0], "-F", *out[1:]]


def command_hint(program: str | None) -> str | None:
    """Court rappel des commandes essentielles de l'éditeur, traduit (`None` si inconnu)."""
    if not program:
        return None
    raw = program.strip()
    if not raw:
        return None
    try:
        parts = shlex.split(raw)
    except ValueError:
        parts = raw.split()
    name = _program_name(parts)
    if name == "nano":
        return tr("nano : Ctrl+S enregistrer · Ctrl+X quitter · Ctrl+W chercher · Alt+u annuler · Ctrl+G aide")
    if _is_helix(name):
        return tr("Helix : i écrire · Échap normal · :wq enregistrer et quitter · :q! quitter · Espace menu")
    if name in ("nvim", "vim", "vi"):
        return tr("Vim : i écrire · Échap normal · :wq enregistrer et quitter · :q! quitter · / chercher")
    if name == "micro":
        return tr("micro : Ctrl+S enregistrer · Ctrl+Q quitter · Ctrl+F chercher · Ctrl+Z annuler")
    if name == "emacs":
        return tr("Emacs : Ctrl+X Ctrl+S enregistrer · Ctrl+X Ctrl+C quitter · Ctrl+S chercher")
    if name == "kak":
        return tr("Kakoune : i écrire · Échap normal · :wq enregistrer et quitter · :q! quitter")
    return None


def build_argv(editor: Sequence[str], target: Target) -> list[str]:
    """Commande complète qui ouvre `target` dans `editor`."""
    if _is_template(editor):
        line = str(target.line if target.line is not None else 1)
        col = str(target.col if target.col is not None else 1)
        return [
            arg.replace("{file}", target.file).replace("{line}", line).replace("{col}", col)
            for arg in editor
        ]
    argv = list(editor)
    if target.line is None:
        argv.append(target.file)
        return argv
    name = _program_name(editor)
    if _is_helix(name):
        if target.col is not None:
            argv.append(f"{target.file}:{target.line}:{target.col}")
        else:
            argv.append(f"{target.file}:{target.line}")
        return argv
    if name in ("kak", "micro", "emacs") and target.col is not None:
        jump = f"+{target.line}:{target.col}"
    elif name == "nano" and target.col is not None:
        jump = f"+{target.line},{target.col}"
    else:
        jump = f"+{target.line}"
    argv.append(jump)
    argv.append(target.file)
    return argv


def quote(arg: str) -> str:
    """Cite un argument pour bash, zsh et fish : intact si sûr, sinon guillemets simples (`'` → `'\\''`)."""
    if arg and all((c.isascii() and c.isalnum()) or c in _SAFE_SHELL_EXTRA for c in arg):
        return arg
    return "'" + arg.replace("'", "'\\''") + "'"


def shell_line(argv: Sequence[str]) -> str:
    """Ligne tapée dans le shell (sans Entrée)."""
    return " ".join(quote(arg) for arg in argv)


def process_names(editor: Sequence[str]) -> tuple[str, ...]:
    """Noms de processus (`/proc/<pid>/comm`) qui comptent comme cet éditeur, pour le réutiliser."""
    name = _program_name(editor)
    if name in ("hx", "helix"):
        return ("hx", "helix")
    if name == "nano":
        return ("nano",)
    if name == "nvim":
        return ("nvim",)
    if name == "vim":
        return ("vim",)
    if name == "vi":
        return ("vi", "vim")
    return ()


def nano_reuse_steps(editor: Sequence[str], target: Target, same_file: bool = False) -> list[bytes] | None:
    """Séquences d'octets à envoyer à un `nano -F` déjà ouvert pour ouvrir `target` (ou aller à sa
    ligne si c'est déjà le fichier courant). `None` si l'éditeur n'est pas `nano` ou si le chemin
    contient un caractère de contrôle."""
    if _program_name(editor) != "nano":
        return None
    file = target.file
    if not file or any(ord(c) < 0x20 or ord(c) == 0x7F for c in file):
        return None
    goto: bytes | None = None
    if target.line is not None:
        pos = f"{target.line},{target.col}" if target.col is not None else str(target.line)
        goto = f"\x1f{pos}\r".encode("utf-8")
    if same_file:
        return [b"\x03", goto] if goto is not None else []
    steps = [b"\x03", b"\x12" + file.encode("utf-8") + b"\r"]
    if goto is not None:
        steps.append(goto)
    return steps


def nano_title_shows(title: str, file: str) -> bool:
    """Vrai si la barre de titre de nano (`title`, première ligne de son écran) affiche `file`, le
    chemin tel que sidetty l'a passé à nano : le tampon courant est alors ce fichier. nano y tronque
    à gauche (`...`) un chemin trop long ; il faut alors en voir au moins le dernier dossier."""
    if not file:
        return False
    row = title.rstrip()
    start = row.find(file)
    while start != -1:
        end = start + len(file)
        if (start == 0 or row[start - 1] == " ") and (end == len(row) or row[end] == " "):
            return True
        start = row.find(file, start + 1)
    base = len(file.rsplit("/", 1)[-1])
    for mark in ("...", "…"):
        if row.startswith(mark):
            rest = row[len(mark):]
            for k in range(min(len(rest), len(file)), base, -1):
                if (k == len(rest) or rest[k] == " ") and file.endswith(rest[:k]):
                    return True
    return False


def reuse_command(editor: Sequence[str], target: Target) -> str | None:
    """Commande à taper (après Échap, sans Entrée) dans un éditeur déjà ouvert ; None si impossible."""
    file = target.file
    if any(c.isspace() or ord(c) < 0x20 or ord(c) == 0x7F or c in _REUSE_UNSAFE for c in file):
        return None
    name = _program_name(editor)
    if _is_helix(name):
        if ":" in file:
            return None
        if target.line is not None and target.col is not None:
            return f":open {file}:{target.line}:{target.col}"
        if target.line is not None:
            return f":open {file}:{target.line}"
        return f":open {file}"
    if name in ("nvim", "vim", "vi"):
        if target.line is not None:
            return f":drop +{target.line} {file}"
        return f":drop {file}"
    return None


def passthrough_keys(foreground: str | None) -> str:
    """Lettres des raccourcis `Alt+Maj` laissées au programme au premier plan (Helix : `Alt-U` et `Alt-C`)."""
    if foreground is not None and _is_helix(foreground):
        return "CU"
    return ""


def first_hunk_line(diff: str) -> int | None:
    """Première ligne (côté nouveau fichier) du premier bloc d'un diff unifié (`@@ -a,b +c,d @@` → `c`)."""
    for line in diff.splitlines():
        if line.startswith("@@ "):
            for word in line.split():
                if word.startswith("+"):
                    start = word[1:].split(",", 1)[0]
                    if start.isascii() and start.isdigit():
                        return max(1, int(start))
                    return None
            return None
    return None


_KNOWN_DISTROS = frozenset(("ubuntu", "debian", "fedora", "arch"))


def _unquote_os_release_value(raw: str) -> str:
    trimmed = raw.strip()
    if len(trimmed) >= 2 and (
        (trimmed[0] == '"' and trimmed[-1] == '"')
        or (trimmed[0] == "'" and trimmed[-1] == "'")
    ):
        return trimmed[1:-1]
    return trimmed


def distro_from_os_release(text: str) -> str | None:
    """Détecte la distribution Linux depuis `/etc/os-release` (`ID` puis `ID_LIKE`)."""
    distro_id: str | None = None
    id_like: str | None = None

    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, val = line.split("=", 1)
        key = key.strip()
        parsed = _unquote_os_release_value(val).lower()
        if key == "ID":
            distro_id = parsed
        elif key == "ID_LIKE":
            id_like = parsed

    if distro_id and distro_id in _KNOWN_DISTROS:
        return distro_id
    if id_like:
        for word in id_like.split():
            if word in _KNOWN_DISTROS:
                return word
    return distro_id or None


def distro_from_system() -> str | None:
    """Lit `/etc/os-release` et renvoie la distribution détectée (`None` si illisible)."""
    try:
        with open("/etc/os-release", encoding="utf-8") as handle:
            return distro_from_os_release(handle.read())
    except OSError:
        return None


def helix_install_hint(distro: str | None) -> str | None:
    """Commande d'installation de Helix adaptée à la distribution (`None` si inconnue)."""
    if distro is None:
        return None
    key = distro.strip().lower()
    if key in ("ubuntu", "debian"):
        return "sudo apt install hx"
    if key == "fedora":
        return "sudo dnf install helix"
    if key == "arch":
        return "sudo pacman -S helix"
    return None
