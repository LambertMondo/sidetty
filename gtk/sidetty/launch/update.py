"""Vérification des nouvelles versions : au plus une requête par jour vers l'API des releases
GitHub (hors du fil de l'interface), résultat gardé dans `update-check.json`, partagé avec la
version terminal (`tui/src/launch/update.rs`). Désactivable avec `check_updates = false`.
Ce module n'importe pas GTK."""

import json
import os
import re
import shlex
import urllib.request
from pathlib import Path

REPO = "LambertMondo/sidetty"
CHECK_INTERVAL = 24 * 3600
API_URL = f"https://api.github.com/repos/{REPO}/releases/latest"
INSTALLER_URL = f"https://raw.githubusercontent.com/{REPO}/main/install-gtk.sh"
_VERSION_RE = re.compile(r"^v?(\d+)(?:\.(\d+))?(?:\.(\d+))?$")


def parse_version(text):
    """`v0.6.0` ou `0.6.0` → (0, 6, 0). Les préversions (`-rc1`) ne comptent pas."""
    if not isinstance(text, str):
        return None
    match = _VERSION_RE.match(text.strip())
    if match is None:
        return None
    return tuple(int(part or 0) for part in match.groups())


def is_newer(candidate, current):
    a, b = parse_version(candidate), parse_version(current)
    return a is not None and b is not None and a > b


def release_url(version):
    return f"https://github.com/{REPO}/releases/tag/v{version}"


def parse_release(text):
    """Lit la réponse de `GET /repos/{REPO}/releases/latest` → (version, url) ou None."""
    try:
        data = json.loads(text)
    except (ValueError, TypeError):
        return None
    if not isinstance(data, dict) or data.get("draft") is True or data.get("prerelease") is True:
        return None
    tag = data.get("tag_name")
    if parse_version(tag) is None:
        return None
    version = tag.strip().lstrip("v")
    url = data.get("html_url")
    if not isinstance(url, str) or not url.startswith("https://"):
        url = release_url(version)
    return version, url


def cache_path(config_dir):
    return Path(config_dir) / "update-check.json"


def load_cache(path):
    try:
        data = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    return data if isinstance(data, dict) else {}


def save_cache(path, cache):
    path = Path(path)
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_name(f"{path.name}.tmp.{os.getpid()}")
        tmp.write_text(json.dumps(cache, indent=2) + "\n", encoding="utf-8")
        os.replace(tmp, path)
    except OSError:
        pass


def due(cache, now):
    """Faut-il interroger GitHub ? (jamais fait, plus d'un jour, ou horloge revenue en arrière)"""
    checked = cache.get("checked_at")
    if isinstance(checked, bool) or not isinstance(checked, int):
        return True
    return now - checked >= CHECK_INTERVAL or checked > now


def pending(cache, current):
    """Version à proposer d'après le cache : plus récente que `current` et non ignorée."""
    latest = cache.get("latest")
    if not is_newer(latest, current) or cache.get("skipped") == latest:
        return None
    url = cache.get("url")
    if not isinstance(url, str) or not url.startswith("https://"):
        url = release_url(latest)
    return latest, url


def record(cache, release, now):
    """Enregistre le résultat d'une requête (None : échec, on réessaiera demain)."""
    cache["checked_at"] = int(now)
    if release is not None:
        cache["latest"], cache["url"] = release


def fetch(version, timeout=10):
    """Interroge GitHub (bloquant : à appeler hors du fil de l'interface)."""
    request = urllib.request.Request(
        API_URL, headers={"Accept": "application/vnd.github+json", "User-Agent": f"sidetty/{version}"}
    )
    with urllib.request.urlopen(request, timeout=timeout) as response:  # noqa: S310 (URL fixe en https)
        return parse_release(response.read(256 * 1024).decode("utf-8", "replace"))


def releases_dir(data_home, home):
    """Dossier où `install-gtk.sh` range les versions installées depuis les releases :
    `$XDG_DATA_HOME/sidetty/desktop`, sinon `~/.local/share/sidetty/desktop`."""
    base = data_home if data_home and data_home.startswith("/") else os.path.join(home, ".local", "share")
    return Path(base) / "sidetty" / "desktop"


def install_command(package_dir, data_home=None, home=None):
    """Commande de mise à jour de l'application de bureau, d'après la façon dont elle a été
    installée : depuis un clone git (`gtk/install.sh`), on tire la dernière version ; depuis
    l'archive d'une release (`install-gtk.sh`, paquet dans `<releases_dir>/vX.Y.Z/sidetty`), on
    relance l'installeur, en lui nommant la version en cours : après une mise à jour sans
    redémarrage, ce n'est plus celle du lien `sidetty`, et ses fichiers doivent rester. Sinon None
    (on montre seulement les notes)."""
    package = Path(package_dir).resolve()
    root = package.parents[1]
    if (root / ".git").exists() and (root / "gtk" / "install.sh").is_file():
        return f"cd {shlex.quote(str(root))} && git pull --ff-only && ./gtk/install.sh"
    if data_home is None:
        data_home = os.environ.get("XDG_DATA_HOME")
    if home is None:
        home = os.path.expanduser("~")
    if package.parent.parent == releases_dir(data_home, home).resolve():
        running = shlex.quote(package.parent.name)
        return f"curl -fsSL {INSTALLER_URL} | SIDETTY_RUNNING_VERSION={running} sh"
    return None
