"""Recherche dans le contenu d'un projet via `rg --json` ou `git grep`.

Fonctions pures (choix du moteur, construction des arguments, analyse des sorties)
et exécution bornée en processus fils annulable.
Bibliothèque standard uniquement, sans dépendance à GTK/gi.
"""

from __future__ import annotations

from collections.abc import Iterable
from dataclasses import dataclass, field
from enum import Enum
from html import escape as _html_escape
import json
import os
import shutil
import signal
import subprocess
import threading
import time

MAX_MATCHES = 1_000
MAX_LINE_CHARS = 200
DEFAULT_TIMEOUT = 10.0
_MAX_STDERR_BYTES = 64 * 1024


class Engine(str, Enum):
    RG = "rg"
    GIT_GREP = "git_grep"


@dataclass(frozen=True)
class Match:
    path: str
    line: int
    col: int
    text: str
    ranges: list[tuple[int, int]] = field(default_factory=list)


@dataclass
class SearchResult:
    matches: list[Match] = field(default_factory=list)
    truncated: bool = False
    cancelled: bool = False
    timed_out: bool = False
    error: str | None = None


def engine(rg_in_path: bool, is_git_repo: bool) -> Engine | None:
    """Choisit le moteur : `rg` s'il est dans le `PATH`, sinon `git grep` dans un dépôt Git, sinon `None`."""
    if rg_in_path:
        return Engine.RG
    if is_git_repo:
        return Engine.GIT_GREP
    return None


def rg_available() -> bool:
    """Indique si l'exécutable `rg` est présent dans le `PATH`."""
    return shutil.which("rg") is not None


def build_argv(eng: Engine, pattern: str, regex: bool = False) -> list[str]:
    """Construit la ligne de commande exacte pour le moteur choisi."""
    if eng == Engine.RG:
        argv = [
            "rg",
            "--json",
            "--line-number",
            "--column",
            "--smart-case",
            "--max-columns",
            "300",
            "--max-columns-preview",
        ]
        if not regex:
            argv.append("--fixed-strings")
        argv.extend(["-e", pattern])
        return argv
    if eng == Engine.GIT_GREP:
        argv = [
            "git",
            "grep",
            "-n",
            "--column",
            "-I",
            "--untracked",
            "--exclude-standard",
        ]
        if not regex:
            argv.append("-F")
        argv.extend(["-e", pattern])
        return argv
    raise ValueError(f"moteur inconnu : {eng!r}")


def _byte_to_char_idx(text: str, byte_idx: int) -> int:
    if byte_idx <= 0:
        return 0
    raw = text.encode("utf-8")
    if byte_idx >= len(raw):
        return len(text)
    cut = byte_idx
    while cut > 0 and (raw[cut] & 0xC0) == 0x80:
        cut -= 1
    return len(raw[:cut].decode("utf-8"))


def _strip_line_ending(line: str) -> str:
    if line.endswith("\n"):
        line = line[:-1]
    if line.endswith("\r"):
        line = line[:-1]
    return line


def parse_rg_json_line(line: str) -> Match | None:
    """Analyse une ligne JSON produite par `rg --json` ; renvoie `None` si illisible ou hors `match`."""
    stripped = line.strip()
    if not stripped:
        return None
    try:
        ev = json.loads(stripped)
    except ValueError:
        return None
    if not isinstance(ev, dict) or ev.get("type") != "match":
        return None
    data = ev.get("data")
    if not isinstance(data, dict):
        return None
    path_obj = data.get("path")
    lines_obj = data.get("lines")
    line_num = data.get("line_number")
    if (
        not isinstance(path_obj, dict)
        or not isinstance(lines_obj, dict)
        or not isinstance(line_num, int)
        or isinstance(line_num, bool)
        or line_num < 1
    ):
        return None
    path = path_obj.get("text")
    raw_line = lines_obj.get("text")
    if not isinstance(path, str) or not path or not isinstance(raw_line, str):
        return None

    clean = _strip_line_ending(raw_line)
    submatches = data.get("submatches")
    col = 1
    ranges: list[tuple[int, int]] = []
    if isinstance(submatches, list):
        for idx, sub in enumerate(submatches):
            if not isinstance(sub, dict):
                continue
            start_b = sub.get("start")
            end_b = sub.get("end")
            if (
                not isinstance(start_b, int)
                or isinstance(start_b, bool)
                or not isinstance(end_b, int)
                or isinstance(end_b, bool)
                or start_b < 0
                or end_b < 0
            ):
                continue
            sc = _byte_to_char_idx(clean, start_b)
            ec = _byte_to_char_idx(clean, end_b)
            if idx == 0:
                col = sc + 1
            if sc < MAX_LINE_CHARS:
                clipped_end = min(ec, MAX_LINE_CHARS)
                if clipped_end > sc:
                    ranges.append((sc, clipped_end))

    return Match(
        path=path,
        line=line_num,
        col=col,
        text=clean[:MAX_LINE_CHARS],
        ranges=ranges,
    )


def parse_rg_json(lines: str | Iterable[str]) -> list[Match]:
    """Analyse la sortie de `rg --json` (chaîne complète ou itérable de lignes)."""
    seq = lines.splitlines() if isinstance(lines, str) else lines
    results: list[Match] = []
    for line in seq:
        m = parse_rg_json_line(line)
        if m is not None:
            results.append(m)
    return results


def parse_git_grep_line(line: str) -> Match | None:
    """Analyse une ligne `chemin:ligne:colonne:texte` de `git grep -n --column`."""
    clean = _strip_line_ending(line)
    if not clean:
        return None
    pos = 0
    n = len(clean)
    while pos < n:
        c1 = clean.find(":", pos)
        if c1 == -1:
            return None
        if c1 > 0:
            c2 = clean.find(":", c1 + 1)
            if c2 != -1:
                line_str = clean[c1 + 1 : c2]
                if line_str and line_str.isascii() and line_str.isdigit():
                    c3 = clean.find(":", c2 + 1)
                    if c3 != -1:
                        col_str = clean[c2 + 1 : c3]
                        if col_str and col_str.isascii() and col_str.isdigit():
                            line_num = int(line_str)
                            col_byte = int(col_str)
                            if line_num >= 1 and col_byte >= 1:
                                path = clean[:c1]
                                raw_text = clean[c3 + 1 :]
                                col = _byte_to_char_idx(raw_text, col_byte - 1) + 1
                                return Match(
                                    path=path,
                                    line=line_num,
                                    col=col,
                                    text=raw_text[:MAX_LINE_CHARS],
                                    ranges=[],
                                )
        pos = c1 + 1
    return None


def parse_git_grep(output: str | Iterable[str]) -> list[Match]:
    """Analyse la sortie complète de `git grep -n --column`."""
    seq = output.splitlines() if isinstance(output, str) else output
    results: list[Match] = []
    for line in seq:
        m = parse_git_grep_line(line)
        if m is not None:
            results.append(m)
    return results


def display_snippet(m: Match, pattern: str = "", regex: bool = False) -> tuple[str, list[tuple[int, int]]]:
    """Prépare l'extrait pour l'affichage : retire l'indentation de tête, remplace
    les tabulations par des espaces et ajuste les plages à surligner.

    Si le moteur n'a pas fourni de plages (`git grep`) et que la recherche est littérale,
    surligne la correspondance à partir de `m.col`.
    """
    raw_ranges: list[tuple[int, int]]
    if m.ranges:
        raw_ranges = list(m.ranges)
    elif not regex and pattern:
        start = max(0, m.col - 1)
        end = start + len(pattern)
        if end <= len(m.text):
            chunk = m.text[start:end]
            matched = chunk == pattern if any(c.isupper() for c in pattern) else chunk.lower() == pattern.lower()
            raw_ranges = [(start, end)] if matched else []
        else:
            raw_ranges = []
    else:
        raw_ranges = []

    lead = 0
    for ch in m.text:
        if ch in (" ", "\t"):
            lead += 1
        else:
            break
    trimmed = m.text[lead:].replace("\t", " ")
    trimmed_len = len(trimmed)
    ranges: list[tuple[int, int]] = []
    for s, e in raw_ranges:
        ns = min(max(0, s - lead), trimmed_len)
        ne = min(max(0, e - lead), trimmed_len)
        if ne > ns:
            ranges.append((ns, ne))
    return trimmed, ranges


def markup_snippet(text: str, ranges: list[tuple[int, int]]) -> str:
    """Construit du balisage Pango sûr avec les plages `ranges` surlignées."""
    if not ranges:
        return _html_escape(text, quote=False)
    n = len(text)
    parts: list[str] = []
    cur = 0
    for s, e in ranges:
        s = min(max(0, s), n)
        e = min(max(0, e), n)
        if s >= e or e <= cur:
            continue
        s = max(s, cur)
        if s > cur:
            parts.append(_html_escape(text[cur:s], quote=False))
        parts.append(
            f'<span background="#f6d32d" foreground="#1e1e1e" weight="bold">{_html_escape(text[s:e], quote=False)}</span>'
        )
        cur = e
    if cur < n:
        parts.append(_html_escape(text[cur:], quote=False))
    return "".join(parts)


def _kill_group(pid: int) -> None:
    if pid <= 0:
        return
    try:
        os.killpg(pid, signal.SIGKILL)
    except OSError:
        pass


def run_search(
    root: str | os.PathLike[str],
    eng: Engine,
    pattern: str,
    regex: bool = False,
    cancel: threading.Event | None = None,
    max_matches: int = MAX_MATCHES,
    timeout: float = DEFAULT_TIMEOUT,
) -> SearchResult:
    """Lance la recherche en processus fils avec lecture ligne à ligne, troncature à
    `max_matches`, délai maximal `timeout` et annulation via `cancel`."""
    if cancel is not None and cancel.is_set():
        return SearchResult(cancelled=True)

    argv = build_argv(eng, pattern, regex=regex)
    env = dict(os.environ)
    if eng == Engine.GIT_GREP:
        cmd = [argv[0], "-c", "core.quotepath=off", "-c", "color.ui=false", *argv[1:]]
        for key in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"):
            env.pop(key, None)
        env["GIT_OPTIONAL_LOCKS"] = "0"
        env["GIT_TERMINAL_PROMPT"] = "0"
    else:
        cmd = argv

    try:
        proc = subprocess.Popen(
            cmd,
            cwd=os.fspath(root),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
            start_new_session=True,
        )
    except OSError as exc:
        return SearchResult(error=str(exc))

    stderr_chunks: list[bytes] = []

    def _drain_stderr() -> None:
        assert proc.stderr is not None
        kept = 0
        try:
            while True:
                chunk = proc.stderr.read(4096)
                if not chunk:
                    break
                if kept < _MAX_STDERR_BYTES:
                    take = chunk[: _MAX_STDERR_BYTES - kept]
                    stderr_chunks.append(take)
                    kept += len(take)
        except OSError:
            pass

    stderr_thread = threading.Thread(target=_drain_stderr, daemon=True)
    stderr_thread.start()

    done = threading.Event()
    timed_out_flag = threading.Event()
    cancelled_flag = threading.Event()
    deadline = time.monotonic() + timeout

    def _watchdog() -> None:
        while not done.is_set():
            if cancel is not None and cancel.is_set():
                cancelled_flag.set()
                _kill_group(proc.pid)
                return
            rem = deadline - time.monotonic()
            if rem <= 0:
                timed_out_flag.set()
                _kill_group(proc.pid)
                return
            done.wait(min(rem, 0.02))

    watchdog = threading.Thread(target=_watchdog, daemon=True)
    watchdog.start()

    matches: list[Match] = []
    truncated = False
    parser = parse_rg_json_line if eng == Engine.RG else parse_git_grep_line

    assert proc.stdout is not None
    try:
        for raw_line in proc.stdout:
            if cancel is not None and cancel.is_set():
                cancelled_flag.set()
                _kill_group(proc.pid)
                break
            line_text = raw_line.decode("utf-8", "replace")
            m = parser(line_text)
            if m is not None:
                if len(matches) >= max_matches:
                    truncated = True
                    _kill_group(proc.pid)
                    break
                matches.append(m)
    except OSError:
        pass
    finally:
        done.set()
        try:
            proc.stdout.close()
        except OSError:
            pass
        proc.wait()
        watchdog.join()
        stderr_thread.join()
        if proc.stderr is not None:
            try:
                proc.stderr.close()
            except OSError:
                pass

    cancelled = cancelled_flag.is_set() or (cancel is not None and cancel.is_set())
    timed_out = not cancelled and timed_out_flag.is_set()
    error: str | None = None
    if not cancelled and not timed_out and not truncated:
        if proc.returncode not in (0, 1):
            stderr_text = b"".join(stderr_chunks).decode("utf-8", "replace").strip()
            error = stderr_text or f"exit status {proc.returncode}"

    return SearchResult(
        matches=matches,
        truncated=truncated,
        cancelled=cancelled,
        timed_out=timed_out,
        error=error,
    )
