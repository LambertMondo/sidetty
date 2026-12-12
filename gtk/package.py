#!/usr/bin/env python3
"""Archive de l'application de bureau pour une release : `sidetty-gtk-vX.Y.Z.tar.gz` et son
`.sha256`, que `install-gtk.sh` télécharge. Elle ne contient que ce qu'il faut pour lancer et
installer l'application : le paquet `sidetty`, le lanceur `bin/sidetty`, le modèle d'entrée de menu,
`install.sh` et la licence, soit les fichiers suivis par git (le dossier de travail, pour essayer
avant de commiter). Les liens vers les fichiers partagés avec la version terminal (thèmes,
traductions) sont remplacés par leur contenu. L'archive est reproductible : mêmes fichiers, mêmes
octets.

    python3 gtk/package.py [--tag vX.Y.Z] [--out-dir DIR]

`--tag` (CI de release) vérifie que le tag est bien la version de l'application, sans quoi elle
proposerait sans fin la mise à jour vers elle-même.
"""

import argparse
import gzip
import hashlib
import io
import re
import subprocess
import sys
import tarfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
# Chemin dans le dépôt → chemin dans l'archive (sous `sidetty-gtk-vX.Y.Z/`).
SOURCES = {
    "gtk/sidetty": "sidetty",
    "gtk/bin": "bin",
    "gtk/data": "data",
    "gtk/install.sh": "install.sh",
    "LICENSE": "LICENSE",
}
# Fichiers sans lesquels l'archive ne s'installe pas ou l'application ne démarre pas.
REQUIRED = [
    "LICENSE",
    "install.sh",
    "bin/sidetty",
    "data/io.github.LambertMondo.Sidetty.desktop.in",
    "sidetty/__init__.py",
    "sidetty/__main__.py",
    "sidetty/data/style.css",
    "sidetty/data/themes.toml",
    "sidetty/data/helix.toml",
    "sidetty/data/i18n/en.toml",
    "sidetty/data/i18n/commit_prompt.en.txt",
    "sidetty/data/i18n/commit_prompt.fr.txt",
    "sidetty/data/icons/hicolor/scalable/apps/io.github.LambertMondo.Sidetty.svg",
]


def fail(message):
    sys.exit(f"package.py: {message}")


def read_version(path, pattern):
    match = re.search(pattern, path.read_text(encoding="utf-8"), re.MULTILINE)
    if match is None:
        fail(f"version introuvable dans {path.relative_to(REPO)}")
    return match.group(1)


def git(*args):
    return subprocess.run(["git", "-C", str(REPO), *args], check=True, capture_output=True).stdout


def tracked_files():
    """(chemin dans le dépôt, chemin dans l'archive) des fichiers suivis, triés."""
    out = git("ls-files", "-z", "--", *SOURCES)
    files = []
    for raw in out.split(b"\0"):
        if not raw:
            continue
        rel = raw.decode("utf-8")
        for src, dst in SOURCES.items():
            if rel == src or rel.startswith(src + "/"):
                files.append((rel, dst + rel[len(src) :]))
                break
    return sorted(files, key=lambda item: item[1])


def file_bytes(rel):
    """Contenu du fichier, lien symbolique suivi (sa cible doit rester dans le dépôt), et son mode."""
    path = REPO / rel
    target = path.resolve()
    if not target.is_relative_to(REPO):
        fail(f"{rel} pointe hors du dépôt ({target})")
    if not target.is_file():
        fail(f"{rel} manque ou n'est pas un fichier (supprimé sans être retiré de git ?)")
    mode = 0o755 if target.stat().st_mode & 0o100 else 0o644
    return target.read_bytes(), mode


def build(version, out_dir):
    name = f"sidetty-gtk-v{version}"
    mtime = int(git("log", "-1", "--format=%ct").strip() or 0)
    members = []
    directories = set()
    for rel, dst in tracked_files():
        data, mode = file_bytes(rel)
        members.append((f"{name}/{dst}", data, mode))
        parent = Path(dst).parent
        while parent != Path("."):
            directories.add(f"{name}/{parent.as_posix()}")
            parent = parent.parent
    directories.add(name)

    def info(path, mode, size=0, kind=tarfile.REGTYPE):
        entry = tarfile.TarInfo(path)
        entry.type, entry.mode, entry.size, entry.mtime = kind, mode, size, mtime
        entry.uid = entry.gid = 0
        entry.uname = entry.gname = ""
        return entry

    buffer = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=buffer, mtime=0, compresslevel=9) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as tar:
            for directory in sorted(directories):
                tar.addfile(info(directory, 0o755, kind=tarfile.DIRTYPE))
            for path, data, mode in members:
                tar.addfile(info(path, mode, len(data)), io.BytesIO(data))
    archive = buffer.getvalue()

    check(archive, name)
    out_dir.mkdir(parents=True, exist_ok=True)
    archive_path = out_dir / f"{name}.tar.gz"
    archive_path.write_bytes(archive)
    digest = hashlib.sha256(archive).hexdigest()
    (out_dir / f"{name}.tar.gz.sha256").write_text(f"{digest}  {archive_path.name}\n", encoding="utf-8")
    print(f"{archive_path} ({len(archive) / 1024:.0f} Kio, {len(members)} fichiers)")
    print(f"sha256 {digest}")


def check(archive, name):
    """Relit l'archive : un seul dossier, pas de lien, rien hors du dossier, fichiers requis présents."""
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        entries = tar.getmembers()
    paths = {entry.name for entry in entries}
    for entry in entries:
        if not (entry.isfile() or entry.isdir()):
            fail(f"{entry.name} n'est ni un fichier ni un dossier")
        inside = entry.name == name or entry.name.startswith(name + "/")
        if not inside or ".." in entry.name.split("/"):
            fail(f"{entry.name} sort du dossier {name}/")
    missing = [rel for rel in REQUIRED if f"{name}/{rel}" not in paths]
    if missing:
        fail("fichiers manquants dans l'archive : " + ", ".join(missing))
    for rel in ("install.sh", "bin/sidetty"):
        if not tar_mode(entries, f"{name}/{rel}") & 0o100:
            fail(f"{rel} n'est pas exécutable")


def tar_mode(entries, path):
    return next(entry.mode for entry in entries if entry.name == path)


def main():
    parser = argparse.ArgumentParser(description="Archive de release de l'application de bureau.")
    parser.add_argument("--tag", help="tag de la release (vX.Y.Z), vérifié contre la version")
    parser.add_argument("--out-dir", default="dist", help="dossier de sortie (défaut : dist)")
    args = parser.parse_args()

    version = read_version(REPO / "gtk" / "sidetty" / "__init__.py", r'^__version__\s*=\s*"([^"]+)"')
    pyproject = read_version(REPO / "gtk" / "pyproject.toml", r'^version\s*=\s*"([^"]+)"')
    if pyproject != version:
        fail(f"gtk/pyproject.toml ({pyproject}) et gtk/sidetty/__init__.py ({version}) diffèrent")
    if args.tag is not None and args.tag != f"v{version}":
        fail(f"le tag {args.tag} n'est pas la version de l'application (v{version}) : change-la avant de publier")
    build(version, Path(args.out_dir).resolve())


if __name__ == "__main__":
    main()
