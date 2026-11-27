"""Découverte des agents (sous-agents Claude Code et protocole générique sidetty),
états, nettoyage, rendu des journaux en lignes neutres et instructions pour les IA.

Ce module n'importe jamais `gi` : il reste utilisable en ligne de commande et en CI.
"""

from dataclasses import dataclass
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import shutil
import time

from . import i18n

STALE_SECS = 15 * 60
RECENT_FINISHED_SECS = 10 * 60
GRACE_SECS = 30
MAX_PANEL_ROWS = 5
HISTORY_LIMIT = 20
SESSION_MAX_AGE_SECS = 24 * 3600
MAX_INITIAL_LOG_BYTES = 2 * 1024 * 1024
MAX_LINE_CHARS = 4000
MAX_TOOL_RESULT_LINES = 12
MAX_TOOL_SUMMARY_CHARS = 200

INSTRUCTIONS_START = "<!-- sidetty:agents:start -->"
INSTRUCTIONS_END = "<!-- sidetty:agents:end -->"

# Texte destiné aux IA (en anglais dans les deux langues, entouré de marqueurs).
INSTRUCTIONS_TEXT = (
    "<!-- sidetty:agents:start -->\n"
    "## Agents visible in sidetty\n\n"
    "When the environment variable `SIDETTY_AGENT_CMD` is set, you are running inside sidetty.\n"
    "Launch every long-running or background agent (another AI CLI in print mode, a sub-agent\n"
    "script, a long autonomous task) through it, so the user can watch it work:\n\n"
    '    $SIDETTY_AGENT_CMD --name "<what it does, max 40 chars>" -- <command> <args…>\n\n'
    "Output still reaches you as usual and the exit code is preserved. Do not use it for short\n"
    "commands (builds, tests, git). Claude Code sub-agents are detected automatically: no wrapper\n"
    "needed for them.\n"
    "<!-- sidetty:agents:end -->"
)

_RFC3339_RE = re.compile(
    r"^(\d{4})-(\d{2})-(\d{2})[Tt ](\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?(Z|z|([+-])(\d{2}):(\d{2}))$"
)
_ANSI_RE = re.compile(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[@-Z\\-_])")


@dataclass
class Agent:
    key: str
    id: str
    source: str  # "claude" | "generic"
    name: str
    tool: str
    agent_type: str | None
    model: str | None
    project: str
    cwd: str | None
    state: str  # "running" | "succeeded" | "failed" | "cancelled" | "interrupted" | "stale"
    started_at: int
    ended_at: int | None
    last_activity: int
    exit_code: int | None
    log_path: str
    log_format: str  # "claude-jsonl" | "text" | "stream-json"
    pid: int | None = None
    pid_start: int | None = None

    @property
    def is_active(self) -> bool:
        return self.state == "running"

    def duration_secs(self, now: int) -> int:
        if self.state in ("running", "stale"):
            end = now
        else:
            end = self.ended_at if self.ended_at is not None else self.last_activity
        return max(0, end - self.started_at)

    def finished_at(self) -> int:
        return self.ended_at if self.ended_at is not None else self.last_activity


@dataclass
class LogLine:
    kind: str  # "prompt" | "text" | "thinking" | "tool" | "result" | "error" | "end"
    text: str


def agents_dir() -> Path:
    """Dossier du protocole générique (§4.1)."""
    env_dir = os.environ.get("SIDETTY_AGENTS_DIR")
    if env_dir:
        return Path(env_dir)
    state_home = os.environ.get("XDG_STATE_HOME")
    if state_home:
        return Path(state_home) / "sidetty" / "agents"
    return Path.home() / ".local" / "state" / "sidetty" / "agents"


def claude_config_dir() -> Path:
    """Dossier de configuration de Claude Code (§3)."""
    env_dir = os.environ.get("CLAUDE_CONFIG_DIR")
    if env_dir:
        return Path(env_dir)
    return Path.home() / ".claude"


def agent_cmd() -> str:
    """Valeur de `SIDETTY_AGENT_CMD` pour les terminaux (§7)."""
    import sys

    launcher = os.environ.get("SIDETTY_LAUNCHER")
    if launcher:
        return f"{launcher} agent"
    return f"{sys.executable} -m sidetty agent"


# ------------------------------------------------------------------ #
# Dates RFC 3339 et identifiants
# ------------------------------------------------------------------ #


def format_rfc3339_utc(epoch_secs: int) -> str:
    """Formate un horodatage Unix (secondes) en RFC 3339 UTC."""
    dt = datetime.fromtimestamp(int(epoch_secs), tz=timezone.utc)
    return dt.strftime("%Y-%m-%dT%H:%M:%SZ")


def parse_rfc3339(text: str) -> int | None:
    """Lit une date RFC 3339 (fraction de seconde et Z ou décalage ±HH:MM acceptés)."""
    if not isinstance(text, str):
        return None
    m = _RFC3339_RE.match(text.strip())
    if not m:
        return None
    year, month, day = int(m.group(1)), int(m.group(2)), int(m.group(3))
    hour, minute, second = int(m.group(4)), int(m.group(5)), int(m.group(6))
    if second == 60:
        second = 59
    try:
        dt = datetime(year, month, day, hour, minute, second, tzinfo=timezone.utc)
    except ValueError:
        return None
    tz = m.group(8)
    offset = 0
    if tz not in ("Z", "z"):
        sign = 1 if m.group(9) == "+" else -1
        oh, om = int(m.group(10)), int(m.group(11))
        if oh > 23 or om > 59:
            return None
        offset = sign * (oh * 3600 + om * 60)
    return int(dt.timestamp()) - offset


def generate_agent_id(now_secs: int | None = None) -> str:
    """Génère un identifiant `AAAAMMJJTHHMMSSZ-<6 hexadécimaux>`."""
    ts = int(time.time()) if now_secs is None else int(now_secs)
    dt = datetime.fromtimestamp(ts, tz=timezone.utc)
    return f"{dt.strftime('%Y%m%dT%H%M%SZ')}-{os.urandom(3).hex()}"


# ------------------------------------------------------------------ #
# Vivacité des processus (/proc/<pid>/stat)
# ------------------------------------------------------------------ #


def parse_proc_stat(content: str) -> tuple[str, int] | None:
    """Analyse `/proc/<pid>/stat` : renvoie `(état, champ 22 starttime)`.
    Le nom du processus entre parenthèses peut contenir espaces et parenthèses.
    """
    close = content.rfind(")")
    if close == -1:
        return None
    fields = content[close + 1 :].split()
    if len(fields) < 20 or not fields[0]:
        return None
    try:
        starttime = int(fields[19])
    except ValueError:
        return None
    return fields[0][0], starttime


def read_pid_start(pid: int) -> int | None:
    """Lit le champ 22 (`starttime`) de `/proc/<pid>/stat`."""
    try:
        content = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8", errors="replace")
    except OSError:
        return None
    parsed = parse_proc_stat(content)
    return parsed[1] if parsed is not None else None


def is_pid_alive(pid: int, expected_start: int | None = None) -> bool:
    """Vérifie que le processus `pid` existe (non zombie) et que `pid_start` correspond."""
    if not isinstance(pid, int) or isinstance(pid, bool) or pid <= 0:
        return False
    try:
        content = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8", errors="replace")
    except OSError:
        return False
    parsed = parse_proc_stat(content)
    if parsed is None:
        return False
    state, start = parsed
    if state in ("Z", "X"):
        return False
    if expected_start is not None and start != expected_start:
        return False
    return True


# ------------------------------------------------------------------ #
# Chemins, encodage Claude Code, nettoyage de texte
# ------------------------------------------------------------------ #


def encode_claude_path(path: str | Path) -> str:
    """Encodage des chemins utilisé par Claude Code dans `projects/`."""
    s = str(path)
    return "".join(c if (c.isascii() and c.isalnum()) else "-" for c in s)


def _normalize_path(path: str | Path) -> Path:
    p = Path(path)
    try:
        if p.exists():
            return p.resolve()
    except OSError:
        pass
    return Path(os.path.normpath(str(p)))


def path_is_within(candidate: str | Path, project: str | Path) -> bool:
    """Teste si `candidate` est `project` ou un sous-dossier de `project` (par composants)."""
    cand = _normalize_path(candidate)
    proj = _normalize_path(project)
    try:
        cand.relative_to(proj)
        return True
    except ValueError:
        return False


def match_project(candidate: str | Path, projects: list[str]) -> str | None:
    """Renvoie le projet ouvert le plus profond contenant `candidate`."""
    cand = _normalize_path(candidate)
    best: tuple[int, str] | None = None
    for proj in projects:
        norm_p = _normalize_path(proj)
        try:
            cand.relative_to(norm_p)
        except ValueError:
            continue
        depth = len(norm_p.parts)
        if best is None or depth > best[0]:
            best = (depth, proj)
    return best[1] if best is not None else None


def truncate_chars(text: str, max_chars: int) -> str:
    if max_chars <= 0:
        return ""
    if len(text) <= max_chars:
        return text
    if max_chars == 1:
        return "…"
    return text[: max_chars - 1] + "…"


def _is_control(ch: str) -> bool:
    o = ord(ch)
    return o < 0x20 or o == 0x7F or (0x80 <= o <= 0x9F)


def sanitize_text(text: str, max_chars: int) -> str:
    """Nettoie un texte pour affichage : retire les caractères de contrôle, borne la longueur."""
    out = []
    for c in text:
        if c in ("\n", "\r", "\t"):
            out.append(" ")
        elif not _is_control(c):
            out.append(c)
    return truncate_chars("".join(out).strip(), max_chars)


def is_safe_log_filename(name: str) -> bool:
    """Vérifie qu'un nom de fichier de journal est sûr (pas de `/`, pas de `..`)."""
    if not isinstance(name, str) or not name or name in (".", ".."):
        return False
    return "/" not in name and "\\" not in name and "\0" not in name


def _mtime_secs(path: Path) -> int | None:
    try:
        return int(path.stat().st_mtime)
    except OSError:
        return None


def format_duration(secs: int) -> str:
    """Formate une durée courte (`40 s`, `3 min`, `2 h`)."""
    s = max(0, int(secs))
    if s < 60:
        return i18n.tr("{n} s", n=s)
    if s < 3600:
        return i18n.tr_n("{n} min", "{n} min", s // 60)
    return i18n.tr_n("{n} h", "{n} h", s // 3600)


def state_label(agent: Agent, now: int) -> str:
    """Libellé court d'état pour les info-bulles et sous-titres."""
    if agent.state == "running":
        return i18n.tr("en cours")
    if agent.state == "succeeded":
        return i18n.tr("réussi")
    if agent.state == "failed":
        return i18n.tr("échec")
    if agent.state == "cancelled":
        return i18n.tr("arrêté")
    if agent.state == "interrupted":
        return i18n.tr("interrompu")
    return i18n.tr("sans nouvelles depuis {duration}", duration=format_duration(now - agent.last_activity))


def end_line(agent: Agent, now: int) -> LogLine | None:
    """Ligne de fin affichée en bas d'un onglet quand l'agent n'est plus actif (§2.2)."""
    if agent.state == "running":
        return None
    if agent.state == "succeeded":
        text = i18n.tr("✓ Terminé en {duration}", duration=format_duration(agent.duration_secs(now)))
    elif agent.state == "failed":
        if agent.exit_code is not None:
            text = i18n.tr("✗ Code de sortie {code}", code=agent.exit_code)
        else:
            text = i18n.tr("✗ Échec")
    elif agent.state == "cancelled":
        text = i18n.tr("■ Arrêté par l'utilisateur")
    elif agent.state == "interrupted":
        text = i18n.tr("? Interrompu")
    else:
        text = i18n.tr("? Plus de nouvelles depuis {duration}", duration=format_duration(now - agent.last_activity))
    return LogLine("end", text)


# ------------------------------------------------------------------ #
# Source A — sous-agents de Claude Code (§3)
# ------------------------------------------------------------------ #


def _read_first_claude_entry(jsonl_path: Path) -> tuple[str, int | None] | None:
    # Lecture ligne par ligne (balayage toutes les secondes) : le `cwd` est en général dans la
    # toute première ligne ; au plus 20 lignes et 256 Kio.
    lines = []
    try:
        with open(jsonl_path, "rb") as handle:
            budget = 256 * 1024
            while len(lines) < 20 and budget > 0:
                raw = handle.readline(budget)
                if not raw:
                    break
                budget -= len(raw)
                lines.append(raw.decode("utf-8", "replace"))
    except OSError:
        return None
    for line in lines:
        line = line.strip()
        if not line:
            continue
        try:
            val = json.loads(line)
        except ValueError:
            continue
        if not isinstance(val, dict):
            continue
        cwd = val.get("cwd")
        if isinstance(cwd, str) and cwd:
            ts = parse_rfc3339(val.get("timestamp")) if isinstance(val.get("timestamp"), str) else None
            return cwd, ts
    return None


def scan_claude_agents(claude_dir: str | Path, projects: list[str], now: int, all_projects: list[str] | None = None) -> list[Agent]:
    """Balaye les sessions des projets `projects`, mais rattache chaque agent au plus profond de
    tous les projets ouverts (`all_projects`) : un balayage limité au projet actif donne le même
    rattachement qu'un balayage complet. Seuls les agents rattachés à `projects` sont renvoyés."""
    match_against = all_projects if all_projects is not None else projects
    if not projects:
        return []
    projects_root = Path(claude_dir) / "projects"
    try:
        proj_entries = list(projects_root.iterdir())
    except OSError:
        return []
    encoded_prefixes: list[str] = []
    for p in projects:
        for candidate in (encode_claude_path(p), encode_claude_path(_normalize_path(p))):
            if candidate not in encoded_prefixes:
                encoded_prefixes.append(candidate)
    out: list[Agent] = []

    for proj_entry in proj_entries:
        if not proj_entry.is_dir():
            continue
        if not any(proj_entry.name.startswith(pref) for pref in encoded_prefixes):
            continue
        try:
            sessions = list(proj_entry.iterdir())
        except OSError:
            continue
        for sess_entry in sessions:
            if not sess_entry.is_dir():
                continue
            subagents_dir = sess_entry / "subagents"
            if not subagents_dir.is_dir():
                continue
            sess_mtime = _mtime_secs(sess_entry) or 0
            sub_mtime = _mtime_secs(subagents_dir) or 0
            if max(sess_mtime, sub_mtime) < now - SESSION_MAX_AGE_SECS:
                continue
            session_id = sess_entry.name
            try:
                files = list(subagents_dir.iterdir())
            except OSError:
                continue
            for file_entry in files:
                fname = file_entry.name
                if not (fname.startswith("agent-") and fname.endswith(".meta.json")):
                    continue
                agent_id = fname[len("agent-") : -len(".meta.json")]
                if not agent_id:
                    continue
                log_path = subagents_dir / f"agent-{agent_id}.jsonl"
                if not log_path.is_file():
                    continue
                try:
                    meta = json.loads(file_entry.read_text(encoding="utf-8", errors="replace"))
                except (OSError, ValueError):
                    continue
                if not isinstance(meta, dict):
                    continue
                first = _read_first_claude_entry(log_path)
                if first is None:
                    continue
                cwd, first_ts = first
                matched = match_project(cwd, match_against)
                if matched is None or matched not in projects:
                    continue
                meta_mtime = _mtime_secs(file_entry)
                if meta_mtime is None:
                    meta_mtime = now
                log_mtime = _mtime_secs(log_path)
                if log_mtime is None:
                    log_mtime = meta_mtime
                last_activity = max(meta_mtime, log_mtime)
                started_at = first_ts if first_ts is not None else min(meta_mtime, log_mtime)

                finished = meta.get("finished") is True
                stopped = meta.get("stoppedByUser") is True
                if finished and stopped:
                    state = "cancelled"
                elif finished:
                    state = "succeeded"
                elif now - last_activity < STALE_SECS:
                    state = "running"
                else:
                    state = "stale"
                ended_at = meta_mtime if finished else None
                raw_type = meta.get("agentType")
                agent_type = sanitize_text(raw_type, 40) if isinstance(raw_type, str) and raw_type.strip() else None
                raw_desc = meta.get("description")
                if isinstance(raw_desc, str) and raw_desc.strip():
                    raw_name = raw_desc
                elif agent_type:
                    raw_name = agent_type
                else:
                    raw_name = agent_id
                raw_model = meta.get("model") if isinstance(meta.get("model"), str) else meta.get("pickedEffortModel")
                model = sanitize_text(raw_model, 60) if isinstance(raw_model, str) and raw_model.strip() else None

                out.append(
                    Agent(
                        key=f"claude:{session_id}:{agent_id}",
                        id=agent_id,
                        source="claude",
                        name=sanitize_text(raw_name, 60),
                        tool="claude",
                        agent_type=agent_type,
                        model=model,
                        project=matched,
                        cwd=cwd,
                        state=state,
                        started_at=started_at,
                        ended_at=ended_at,
                        last_activity=last_activity,
                        exit_code=None,
                        log_path=str(log_path),
                        log_format="claude-jsonl",
                    )
                )
    return out


# ------------------------------------------------------------------ #
# Source B — protocole générique sidetty (§4)
# ------------------------------------------------------------------ #


def _opt_int(val) -> int | None:
    if isinstance(val, int) and not isinstance(val, bool):
        return val
    return None


def scan_generic_agents(directory: str | Path, projects: list[str], now: int, all_projects: list[str] | None = None) -> list[Agent]:
    """Même règle de rattachement que `scan_claude_agents`."""
    match_against = all_projects if all_projects is not None else projects
    if not projects:
        return []
    root = Path(directory)
    try:
        entries = list(root.iterdir())
    except OSError:
        return []
    out: list[Agent] = []

    for sub_dir in entries:
        if not sub_dir.is_dir():
            continue
        json_path = sub_dir / "agent.json"
        try:
            obj = json.loads(json_path.read_text(encoding="utf-8", errors="replace"))
        except (OSError, ValueError):
            continue
        if not isinstance(obj, dict):
            continue
        if _opt_int(obj.get("protocol")) != 1:
            continue
        agent_id = obj.get("id")
        raw_name = obj.get("name")
        raw_project = obj.get("project")
        raw_started = obj.get("started_at")
        raw_state = obj.get("state")
        log_name = obj.get("log")
        if not (isinstance(agent_id, str) and agent_id):
            continue
        if not (isinstance(raw_name, str) and raw_name.strip()):
            continue
        if not (isinstance(raw_project, str) and raw_project.startswith("/")):
            continue
        started_at = parse_rfc3339(raw_started) if isinstance(raw_started, str) else None
        if started_at is None:
            continue
        if not isinstance(raw_state, str):
            continue
        if not isinstance(log_name, str) or not is_safe_log_filename(log_name):
            continue
        log_path = sub_dir / log_name
        try:
            canon_dir = sub_dir.resolve()
            if log_path.exists():
                log_path.resolve().relative_to(canon_dir)
        except (OSError, ValueError):
            continue
        matched = match_project(raw_project, match_against)
        if matched is None or matched not in projects:
            continue

        json_mtime = _mtime_secs(json_path)
        if json_mtime is None:
            json_mtime = now
        log_mtime = _mtime_secs(log_path)
        if log_mtime is None:
            log_mtime = json_mtime
        last_activity = max(json_mtime, log_mtime)

        pid = _opt_int(obj.get("pid"))
        if pid is not None and pid <= 0:
            pid = None
        pid_start = _opt_int(obj.get("pid_start"))
        if pid_start is not None and pid_start < 0:
            pid_start = None

        if raw_state in ("succeeded", "failed", "cancelled"):
            state = raw_state
        elif raw_state == "running":
            if pid is not None:
                state = "running" if is_pid_alive(pid, pid_start) else "interrupted"
            else:
                state = "running" if (now - last_activity < STALE_SECS) else "stale"
        else:
            continue

        ended_at = parse_rfc3339(obj.get("ended_at")) if isinstance(obj.get("ended_at"), str) else None
        exit_code = _opt_int(obj.get("exit_code"))
        raw_tool = obj.get("tool")
        tool = sanitize_text(raw_tool, 30) if isinstance(raw_tool, str) else ""
        raw_model = obj.get("model")
        model = sanitize_text(raw_model, 60) if isinstance(raw_model, str) and raw_model.strip() else None
        raw_cwd = obj.get("cwd")
        cwd = raw_cwd if isinstance(raw_cwd, str) and raw_cwd else None
        log_format = "stream-json" if obj.get("log_format") == "stream-json" else "text"

        out.append(
            Agent(
                key=f"generic:{agent_id}",
                id=agent_id,
                source="generic",
                name=sanitize_text(raw_name, 60),
                tool=tool,
                agent_type=None,
                model=model,
                project=matched,
                cwd=cwd,
                state=state,
                started_at=started_at,
                ended_at=ended_at,
                last_activity=last_activity,
                exit_code=exit_code,
                log_path=str(log_path),
                log_format=log_format,
                pid=pid,
                pid_start=pid_start,
            )
        )
    return out


def sort_agents(agents: list[Agent]) -> list[Agent]:
    """Tri : actifs d'abord, puis du plus récent au plus ancien."""
    return sorted(agents, key=lambda a: (0 if a.is_active else 1, -a.started_at, a.key))


def scan_all(
    claude_dir: str | Path,
    generic_dir: str | Path,
    projects: list[str],
    now: int | None = None,
    all_projects: list[str] | None = None,
) -> dict[str, list[Agent]]:
    """Balaye les projets `projects` ; le rattachement tient compte de `all_projects`."""
    ts = int(time.time()) if now is None else int(now)
    by_project: dict[str, list[Agent]] = {p: [] for p in projects}
    found = scan_claude_agents(claude_dir, projects, ts, all_projects) + scan_generic_agents(generic_dir, projects, ts, all_projects)
    for agent in found:
        by_project.setdefault(agent.project, []).append(agent)
    for proj, items in by_project.items():
        by_project[proj] = sort_agents(items)
    return by_project


def active_count(agents: list[Agent]) -> int:
    return sum(1 for a in agents if a.is_active)


def panel_agents(agents: list[Agent], last_active_seen: int | None, now: int) -> list[Agent]:
    """Règles d'affichage du carré (§2.1)."""
    has_active = any(a.is_active for a in agents)
    in_grace = last_active_seen is not None and (now - last_active_seen) < GRACE_SECS
    if not has_active and not in_grace:
        return []
    visible = [a for a in agents if a.is_active or (now - a.finished_at()) <= RECENT_FINISHED_SECS]
    return sort_agents(visible)


def history_agents(agents: list[Agent]) -> list[Agent]:
    """Les 20 derniers agents du projet, tous états confondus (§2.4)."""
    return sort_agents(agents)[:HISTORY_LIMIT]


# ------------------------------------------------------------------ #
# Nettoyage (§4.3)
# ------------------------------------------------------------------ #


_AGENT_ID_RE = re.compile(r"\d{8}T\d{6}Z-[0-9a-f]{6}")


def is_agent_id(name: str) -> bool:
    """Vrai si `name` a la forme d'un identifiant d'agent (`AAAAMMJJTHHMMSSZ-xxxxxx`)."""
    return _AGENT_ID_RE.fullmatch(name) is not None


def cleanup_agents(directory: str | Path, retention_days: int, now: int | None = None) -> None:
    """Supprime les dossiers d'agents terminés depuis plus de `retention_days` jours. Ne touche
    jamais un agent vivant, ni un dossier dont le nom n'est pas un identifiant d'agent (si
    `SIDETTY_AGENTS_DIR` désigne par erreur un dossier existant, rien d'autre n'y est effacé), ni
    un lien symbolique."""
    ts = int(time.time()) if now is None else int(now)
    cutoff = ts - max(1, int(retention_days)) * 86_400
    root = Path(directory)
    try:
        entries = list(root.iterdir())
    except OSError:
        return
    for sub_dir in entries:
        if sub_dir.is_symlink() or not sub_dir.is_dir() or not is_agent_id(sub_dir.name):
            continue
        json_path = sub_dir / "agent.json"
        dir_mtime = _mtime_secs(sub_dir)
        if dir_mtime is None:
            dir_mtime = ts
        json_mtime = _mtime_secs(json_path)
        if json_mtime is None:
            json_mtime = dir_mtime
        obj = None
        try:
            parsed = json.loads(json_path.read_text(encoding="utf-8", errors="replace"))
            if isinstance(parsed, dict):
                obj = parsed
        except (OSError, ValueError):
            pass

        if obj is not None:
            log_name = obj.get("log")
            log_mtime = json_mtime
            if isinstance(log_name, str) and is_safe_log_filename(log_name):
                lm = _mtime_secs(sub_dir / log_name)
                if lm is not None:
                    log_mtime = lm
            last_activity = max(json_mtime, log_mtime)
            if obj.get("state") == "running":
                pid = _opt_int(obj.get("pid"))
                pid_start = _opt_int(obj.get("pid_start"))
                if pid is not None and pid > 0:
                    if is_pid_alive(pid, pid_start):
                        continue
                elif ts - last_activity < STALE_SECS:
                    continue
            ref_ts = parse_rfc3339(obj.get("ended_at")) if isinstance(obj.get("ended_at"), str) else None
            if ref_ts is None:
                ref_ts = last_activity
            if ref_ts < cutoff:
                shutil.rmtree(sub_dir, ignore_errors=True)
        elif dir_mtime < cutoff:
            shutil.rmtree(sub_dir, ignore_errors=True)


# ------------------------------------------------------------------ #
# Rendu des journaux et lecture incrémentale (§2.2)
# ------------------------------------------------------------------ #


def strip_ansi(text: str) -> str:
    return _ANSI_RE.sub("", text)


def clean_text_line(raw: str) -> str:
    stripped = strip_ansi(raw)
    no_trailing_cr = stripped.rstrip("\r")
    last_seg = no_trailing_cr.rsplit("\r", 1)[-1]
    out = []
    for c in last_seg:
        if c == "\t":
            out.append("    ")
        elif not _is_control(c):
            out.append(c)
    return truncate_chars("".join(out), MAX_LINE_CHARS)


def _tool_summary(name: str, inp) -> str:
    specific = None
    if isinstance(inp, dict):
        if name == "Bash":
            specific = inp.get("command")
        elif name in ("Read", "Edit", "Write"):
            specific = inp.get("file_path") if isinstance(inp.get("file_path"), str) else inp.get("path")
        elif name in ("Grep", "Glob"):
            specific = inp.get("pattern")
        elif name == "WebFetch":
            specific = inp.get("url")
        elif name == "Agent":
            specific = inp.get("description")
    if isinstance(specific, str):
        raw = specific
    elif inp is not None:
        raw = json.dumps(inp, ensure_ascii=False, separators=(",", ":"), sort_keys=True)
    else:
        raw = ""
    return sanitize_text(raw, MAX_TOOL_SUMMARY_CHARS)


def _push_multiline(out: list[LogLine], kind: str, text: str) -> None:
    for line in text.replace("\r\n", "\n").split("\n"):
        out.append(LogLine(kind, clean_text_line(line)))


def _push_tool_result(out: list[LogLine], content, is_error: bool) -> None:
    if isinstance(content, str):
        raw = content
    elif isinstance(content, list):
        parts = []
        for item in content:
            if isinstance(item, dict) and item.get("type") == "text" and isinstance(item.get("text"), str):
                parts.append(item["text"])
        raw = "\n".join(parts)
    else:
        return
    if not raw:
        return
    lines = raw.replace("\r\n", "\n").split("\n")
    kind = "error" if is_error else "result"
    for idx, line in enumerate(lines[:MAX_TOOL_RESULT_LINES]):
        prefix = "↳ " if idx == 0 else "  "
        out.append(LogLine(kind, f"{prefix}{clean_text_line(line)}"))
    if len(lines) > MAX_TOOL_RESULT_LINES:
        extra = len(lines) - MAX_TOOL_RESULT_LINES
        more = i18n.tr_n("… ({n} ligne de plus)", "… ({n} lignes de plus)", extra)
        out.append(LogLine(kind, f"  {more}"))


def render_claude_jsonl_line(line: str, state: dict) -> list[LogLine]:
    """Rend une ligne JSON complète d'un journal Claude Code (`.jsonl`)."""
    trimmed = line.strip()
    if not trimmed:
        return []
    try:
        obj = json.loads(trimmed)
    except ValueError:
        return []
    if not isinstance(obj, dict):
        return []
    line_type = obj.get("type")
    if not isinstance(line_type, str):
        return []
    if line_type == "attachment" or line_type.startswith("api-request"):
        return []
    msg = obj.get("message")
    if not isinstance(msg, dict):
        return []
    content = msg.get("content")
    out: list[LogLine] = []

    if line_type == "user":
        if isinstance(content, str):
            if not state.get("seen_prompt"):
                state["seen_prompt"] = True
                out.append(LogLine("prompt", f"▶ {i18n.tr('Consigne')}"))
            _push_multiline(out, "text", content)
        elif isinstance(content, list):
            for block in content:
                if not isinstance(block, dict):
                    continue
                btype = block.get("type")
                if btype == "tool_result":
                    _push_tool_result(out, block.get("content"), block.get("is_error") is True)
                elif btype == "text" and isinstance(block.get("text"), str):
                    if not state.get("seen_prompt"):
                        state["seen_prompt"] = True
                        out.append(LogLine("prompt", f"▶ {i18n.tr('Consigne')}"))
                    _push_multiline(out, "text", block["text"])
    elif line_type == "assistant":
        if isinstance(content, str):
            _push_multiline(out, "text", content)
        elif isinstance(content, list):
            for block in content:
                if not isinstance(block, dict):
                    continue
                btype = block.get("type")
                if btype == "thinking":
                    out.append(LogLine("thinking", f"· {i18n.tr('réflexion')}"))
                elif btype == "text" and isinstance(block.get("text"), str):
                    _push_multiline(out, "text", block["text"])
                elif btype == "tool_use":
                    name = block.get("name") if isinstance(block.get("name"), str) else "?"
                    summary = _tool_summary(name, block.get("input"))
                    text = f"⚙ {name} {summary}" if summary else f"⚙ {name}"
                    out.append(LogLine("tool", text))
    return out


class LogTailer:
    """Lecteur incrémental d'un journal d'agent (2 derniers Mio à l'ouverture, puis suite)."""

    def __init__(self, path: str | Path, log_format: str):
        self.path = Path(path)
        self.log_format = log_format
        self.offset = 0
        self.initialized = False
        self.partial = b""
        self._state = {"seen_prompt": False}

    def read_next(self, eof_flush: bool = False) -> list[LogLine]:
        try:
            size = self.path.stat().st_size
            with open(self.path, "rb") as handle:
                if not self.initialized:
                    self.initialized = True
                    if size > MAX_INITIAL_LOG_BYTES:
                        start = size - MAX_INITIAL_LOG_BYTES
                        handle.seek(start)
                        raw = handle.read()
                        self.offset = start + len(raw)
                        nl = raw.find(b"\n")
                        raw = raw[nl + 1 :] if nl != -1 else b""
                    else:
                        raw = handle.read()
                        self.offset = len(raw)
                else:
                    if size < self.offset:
                        self.offset = 0
                        self.partial = b""
                    if size > self.offset:
                        handle.seek(self.offset)
                        raw = handle.read()
                        self.offset += len(raw)
                    else:
                        raw = b""
        except OSError:
            return []

        buf = self.partial + raw
        self.partial = b""
        out: list[LogLine] = []
        parts = buf.split(b"\n")
        complete = parts[:-1]
        remainder = parts[-1]
        for chunk in complete:
            self._push_raw_line(chunk, out)
        if remainder:
            if eof_flush:
                if self.log_format == "claude-jsonl":
                    rendered = render_claude_jsonl_line(remainder.decode("utf-8", "replace"), self._state)
                    if rendered:
                        out.extend(rendered)
                    else:
                        self.partial = remainder
                else:
                    self._push_raw_line(remainder, out)
            else:
                self.partial = remainder
        return out

    def _push_raw_line(self, raw_bytes: bytes, out: list[LogLine]) -> None:
        text = raw_bytes.decode("utf-8", "replace")
        if self.log_format == "claude-jsonl":
            out.extend(render_claude_jsonl_line(text, self._state))
        else:
            out.append(LogLine("text", clean_text_line(text)))


# ------------------------------------------------------------------ #
# Instructions pour les IA (§8)
# ------------------------------------------------------------------ #


def existing_instruction_files(home: str | Path | None = None) -> list[tuple[str, Path]]:
    """Fichiers d'instructions utilisateur connus qui existent sur le poste."""
    base = Path.home() if home is None else Path(home)
    candidates = [
        ("Claude Code", base / ".claude" / "CLAUDE.md"),
        ("Codex", base / ".codex" / "AGENTS.md"),
        ("Gemini CLI", base / ".gemini" / "GEMINI.md"),
    ]
    return [(label, path) for label, path in candidates if path.is_file()]


def _append_block(content: str) -> str:
    if not content:
        return INSTRUCTIONS_TEXT + "\n"
    if content.endswith("\n\n"):
        return content + INSTRUCTIONS_TEXT + "\n"
    if content.endswith("\n"):
        return content + "\n" + INSTRUCTIONS_TEXT + "\n"
    return content + "\n\n" + INSTRUCTIONS_TEXT + "\n"


def upsert_instructions(path: str | Path) -> str:
    """Ajoute ou remplace le bloc d'instructions entre marqueurs (atomique, droits conservés)."""
    target = Path(path)
    # Fichier géré par lien symbolique (dépôt de dotfiles) : on écrit dans sa cible, sinon le
    # remplacement final transformerait le lien en fichier ordinaire.
    if target.is_symlink():
        target = target.resolve(strict=True)
    mode = None
    try:
        st = target.stat()
        mode = st.st_mode & 0o7777
        content = target.read_text(encoding="utf-8")
    except FileNotFoundError:
        content = ""

    start = content.find(INSTRUCTIONS_START)
    end = content.find(INSTRUCTIONS_END)
    if start != -1 and end != -1 and start < end:
        end_pos = end + len(INSTRUCTIONS_END)
        new_content = content[:start] + INSTRUCTIONS_TEXT + content[end_pos:]
        outcome = "replaced"
    else:
        new_content = _append_block(content)
        outcome = "appended"

    tmp = target.parent / f".{target.name}.sidetty-{os.getpid()}.tmp"
    flags = os.O_WRONLY | os.O_CREAT | os.O_TRUNC
    fd = os.open(tmp, flags, mode if mode is not None else 0o644)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write(new_content)
            handle.flush()
            os.fsync(handle.fileno())
        if mode is not None:
            os.chmod(tmp, mode)
        os.replace(tmp, target)
    except Exception:
        try:
            tmp.unlink()
        except OSError:
            pass
        raise
    return outcome
