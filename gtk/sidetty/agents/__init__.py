"""Découverte des agents (sous-agents Claude Code et protocole générique sidetty),
états, nettoyage, rendu des journaux en lignes neutres et instructions pour les IA.

Ce module n'importe jamais `gi` : il reste utilisable en ligne de commande et en CI.
"""

from dataclasses import dataclass, field
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import signal
import time

from .. import i18n

STALE_SECS = 15 * 60
RECENT_FINISHED_SECS = 10 * 60
GRACE_SECS = 30
MAX_PANEL_ROWS = 5
HISTORY_LIMIT = 20
SESSION_MAX_AGE_SECS = 24 * 3600
MAX_INITIAL_LOG_BYTES = 2 * 1024 * 1024
MAX_DETECT_BYTES = 1024 * 1024
# Lignes non vides examinées pour trouver le début d'un flux : une CLI peut écrire des
# avertissements (stderr) avant son premier événement JSON.
MAX_DETECT_LINES = 50
MAX_LINE_CHARS = 4000
MAX_TOOL_RESULT_LINES = 12
MAX_TOOL_SUMMARY_CHARS = 200
MAX_TASK_ITEMS = 30
PROMPT_COLLAPSE_LINES = 8
MAX_ENTRIES = 5_000
PRUNE_ENTRIES_TO = 4_000
AGY_TRANSCRIPT_WAIT_SECS = 10.0
FORCE_STOP_DELAY_SECS = 5.0
MAX_PID = (1 << 31) - 1
LANDMARK_KINDS = frozenset(("prompt", "text", "error"))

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
    "The user reads the agent's output live in a tab. sidetty turns these event streams into a\n"
    "readable conversation, so always launch these CLIs with exactly these output options:\n\n"
    '    claude -p "<task>" --output-format stream-json --verbose\n'
    '    codex exec --json "<task>"\n'
    '    agy --print "<task>" --output-format stream-json\n\n'
    "Other formats leave the tab empty until the end, or fill it with raw JSON. Any other program\n"
    "should print plain text as it works. Launch one agent per call, directly: a script that runs\n"
    "several agents, or filters or hides their output, breaks the display. If the stream is too\n"
    "long for you, redirect the launcher's own output (`… -- agy … > run.jsonl 2>&1`) and read the\n"
    "end of the file: the tab still shows everything.\n\n"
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
    command: list[str] = field(default_factory=list)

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
class LogEntry:
    kind: str  # "prompt" | "thinking" | "text" | "tool" | "result" | "error" | "plain" | "end"
    text: str


def prune_entries(entries: list[LogEntry]) -> int:
    """Élagage avec hystérésis : au-delà de 5 000 entrées, on revient à 4 000."""
    if len(entries) > MAX_ENTRIES:
        excess = len(entries) - PRUNE_ENTRIES_TO
        del entries[:excess]
        return excess
    return 0


def default_agy_brain_dir() -> Path:
    """Dossier par défaut contenant les transcripts d'agy."""
    return Path.home() / ".gemini" / "antigravity-cli" / "brain"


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
# Arrêt d'un agent (SIGTERM / SIGKILL sécurisé par pid_start)
# ------------------------------------------------------------------ #


class StopError(Exception):
    """Erreur traduite lors de la vérification ou de l'envoi d'un signal d'arrêt."""

    def __init__(self, code: str, message: str):
        super().__init__(message)
        self.code = code  # "not_stoppable" | "already_finished" | "signal_failed"
        self.message = message


def stop_decision(last_term_at: float | None, now: float) -> str:
    """Décide l'action à proposer lors d'une demande d'arrêt selon l'instant du dernier SIGTERM."""
    if last_term_at is None:
        return "ask_term"
    if now - last_term_at >= FORCE_STOP_DELAY_SECS:
        return "ask_kill"
    return "already_requested"


def stop_target(agent: Agent) -> int:
    """Vérifie toutes les conditions de sécurité avant l'arrêt et renvoie le PID cible."""
    if agent.source != "generic":
        raise StopError("not_stoppable", i18n.tr("Cet agent ne peut pas être arrêté depuis sidetty"))
    if agent.state != "running":
        raise StopError("already_finished", i18n.tr("L'agent est déjà terminé"))
    pid = agent.pid
    pid_start = agent.pid_start
    if (
        not isinstance(pid, int)
        or isinstance(pid, bool)
        or not isinstance(pid_start, int)
        or isinstance(pid_start, bool)
    ):
        raise StopError("not_stoppable", i18n.tr("Cet agent ne peut pas être arrêté depuis sidetty"))
    if pid < 2 or pid > MAX_PID or pid == os.getpid():
        raise StopError("not_stoppable", i18n.tr("Cet agent ne peut pas être arrêté depuis sidetty"))
    if not is_pid_alive(pid, pid_start):
        raise StopError("already_finished", i18n.tr("L'agent est déjà terminé"))
    return pid


def is_stoppable(agent: Agent) -> bool:
    """Vrai si l'agent peut être arrêté depuis sidetty."""
    try:
        stop_target(agent)
    except StopError:
        return False
    return True


def stop_agent(agent: Agent, force: bool = False) -> None:
    """Envoie SIGTERM (ou SIGKILL si `force`) uniquement au PID vérifié de l'agent."""
    pid = stop_target(agent)
    sig = signal.SIGKILL if force else signal.SIGTERM
    try:
        os.kill(pid, sig)
    except ProcessLookupError as exc:
        raise StopError("already_finished", i18n.tr("L'agent est déjà terminé")) from exc
    except OSError as exc:
        err_msg = exc.strerror or str(exc)
        raise StopError("signal_failed", i18n.tr("Impossible d'arrêter l'agent : {err}", err=err_msg)) from exc


# ------------------------------------------------------------------ #
# Repères de navigation (onglet d'agent)
# ------------------------------------------------------------------ #


def is_landmark_kind(kind: str) -> bool:
    """Vrai si l'entrée est un repère de navigation (`n` / `N`) : consigne, réponse ou erreur."""
    return kind in LANDMARK_KINDS


def jump_landmark(positions, current: float, forward: bool, eps: float = 0.0):
    """Renvoie la position du repère suivant (`forward=True`) ou précédent (`False`), ou `None`."""
    if forward:
        for pos in positions:
            if pos > current + eps:
                return pos
        return None
    for pos in reversed(positions):
        if pos < current - eps:
            return pos
    return None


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


def end_line(agent: Agent, now: int) -> LogEntry | None:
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
    return LogEntry("end", text)


def refresh_end_entry(entries: list[LogEntry], agent: Agent, now: int) -> bool:
    """Remplace le texte de la dernière ligne de fin quand l'état final de l'agent arrive après
    elle (processus vu mort avant que le lanceur n'écrive `succeeded` ou `cancelled`).
    Renvoie vrai si une ligne a changé."""
    fresh = end_line(agent, now)
    if fresh is None:
        return False
    for entry in reversed(entries):
        if entry.kind == "end":
            if entry.text == fresh.text:
                return False
            entry.text = fresh.text
            return True
    return False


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
            if log_path.is_symlink():
                log_path.resolve(strict=True).relative_to(canon_dir)
            elif log_path.exists():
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
        raw_cmd = obj.get("command")
        command = [x for x in raw_cmd if isinstance(x, str)] if isinstance(raw_cmd, list) else []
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
                command=command,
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


_CONV_ID_RE = re.compile(r"^[0-9A-Za-z-]{1,64}$")
_AGY_PRIORITY_KEYS = (
    "CommandLine",
    "Path",
    "AbsolutePath",
    "TargetFile",
    "DirectoryPath",
    "SearchPath",
    "SearchDirectory",
    "Query",
    "query",
    "Pattern",
    "Url",
    "Action",
)
_AGY_EXCLUDED_KEYS = frozenset(("toolAction", "toolSummary", "WaitMsBeforeAsync"))


def clean_markdown_text(raw: str) -> str:
    """Nettoie un texte Markdown : ANSI retiré, `\\r\\n` → `\\n`, caractères de contrôle retirés sauf `\\n` et `\\t`."""
    stripped = strip_ansi(raw).replace("\r\n", "\n")
    return "".join(c for c in stripped if c in ("\n", "\t") or not _is_control(c))


def clean_summary(raw: str, max_chars: int) -> str:
    """Nettoie un résumé d'outil ou un titre de tâche : suites d'espaces repliées, ANSI/contrôle retirés."""
    stripped = strip_ansi(raw)
    out = []
    in_ws = True
    for c in stripped:
        if c.isspace():
            if not in_ws:
                out.append(" ")
                in_ws = True
        elif not _is_control(c):
            out.append(c)
            in_ws = False
    return truncate_chars("".join(out).rstrip(), max_chars)


def prompt_from_command(command: list[str]) -> str | None:
    """Extrait la consigne depuis `command` (§2.1) : élément le plus long (hors `command[0]`)
    contenant au moins un caractère d'espacement et ne commençant pas par `-`."""
    best: str | None = None
    best_len = -1
    for arg in command[1:]:
        if not isinstance(arg, str) or arg.startswith("-") or not any(c.isspace() for c in arg):
            continue
        if len(arg) > best_len:
            best = arg
            best_len = len(arg)
    if best is None:
        return None
    cleaned = clean_markdown_text(best)
    return cleaned if cleaned else None


def is_valid_conversation_id(conv_id: str) -> bool:
    """Vérifie qu'un `conversation_id` d'agy correspond à `^[0-9A-Za-z-]{1,64}$`."""
    return isinstance(conv_id, str) and _CONV_ID_RE.match(conv_id) is not None


def find_agy_transcript(brain_dir: str | Path, conv_id: str) -> Path | None:
    """Cherche le transcript agy sous `brain_dir`, sans jamais suivre un lien sortant de `brain_dir`."""
    if not is_valid_conversation_id(conv_id):
        return None
    base = Path(brain_dir)
    try:
        canon_brain = base.resolve(strict=True)
    except OSError:
        return None
    logs_dir = base / conv_id / ".system_generated" / "logs"
    for fname in ("transcript_full.jsonl", "transcript.jsonl"):
        candidate = logs_dir / fname
        try:
            canon = candidate.resolve(strict=True)
            canon.relative_to(canon_brain)
        except (OSError, ValueError):
            continue
        if canon.is_file():
            return canon
    return None


def _format_task_list(tool_name: str, tasks: list[tuple[str, str]]) -> str:
    lines = [tool_name]
    for sym, title in tasks[:MAX_TASK_ITEMS]:
        lines.append(f"{sym} {title}")
    if len(tasks) > MAX_TASK_ITEMS:
        extra = len(tasks) - MAX_TASK_ITEMS
        lines.append(i18n.tr_n("… ({n} tâche de plus)", "… ({n} tâches de plus)", extra))
    return "\n".join(lines)


def _claude_tool_entry_text(name: str, inp) -> str:
    clean_name = sanitize_text(name, 80) if isinstance(name, str) else ""
    display_name = clean_name or "?"
    if display_name == "TodoWrite" and isinstance(inp, dict) and isinstance(inp.get("todos"), list):
        tasks: list[tuple[str, str]] = []
        for item in inp["todos"]:
            if not isinstance(item, dict) or not isinstance(item.get("content"), str):
                continue
            status = item.get("status")
            sym = "✓" if status == "completed" else ("▸" if status == "in_progress" else "○")
            tasks.append((sym, clean_summary(item["content"], MAX_TOOL_SUMMARY_CHARS)))
        return _format_task_list(display_name, tasks)

    specific = None
    if isinstance(inp, dict):
        if display_name == "Bash":
            specific = inp.get("command")
        elif display_name in ("Read", "Edit", "Write"):
            specific = inp.get("file_path") if isinstance(inp.get("file_path"), str) else inp.get("path")
        elif display_name in ("Grep", "Glob"):
            specific = inp.get("pattern")
        elif display_name == "WebFetch":
            specific = inp.get("url")
        elif display_name == "Agent":
            specific = inp.get("description")
    if isinstance(specific, str):
        raw = specific
    elif inp is not None:
        raw = json.dumps(inp, ensure_ascii=False, separators=(",", ":"), sort_keys=True)
    else:
        raw = ""
    summary = clean_summary(raw, MAX_TOOL_SUMMARY_CHARS)
    return f"{display_name} {summary}" if summary else display_name


def agy_tool_entry_text(name: str, args) -> str:
    """Résumé d'un appel d'outil agy (`update_steps` en liste de tâches, ou clé prioritaire / `toolSummary` / JSON compact)."""
    clean_name = sanitize_text(name, 80) if isinstance(name, str) else ""
    display_name = clean_name or "?"
    if display_name == "update_steps" and isinstance(args, dict) and isinstance(args.get("steps"), list):
        tasks: list[tuple[str, str]] = []
        for item in args["steps"]:
            if not isinstance(item, dict) or not isinstance(item.get("title"), str):
                continue
            status = item.get("status")
            sym = "✓" if status == "done" else ("▸" if status == "in_progress" else "○")
            tasks.append((sym, clean_summary(item["title"], MAX_TOOL_SUMMARY_CHARS)))
        return _format_task_list(display_name, tasks)

    raw = ""
    if isinstance(args, dict):
        found = None
        for key in _AGY_PRIORITY_KEYS:
            val = args.get(key)
            if isinstance(val, str) and val.strip():
                found = val
                break
        if found is not None:
            raw = found
        elif isinstance(args.get("toolSummary"), str) and args["toolSummary"].strip():
            raw = args["toolSummary"]
        else:
            filtered = {k: v for k, v in args.items() if k not in _AGY_EXCLUDED_KEYS}
            if filtered:
                raw = json.dumps(filtered, ensure_ascii=False, separators=(",", ":"), sort_keys=True)
    elif args is not None:
        raw = json.dumps(args, ensure_ascii=False, separators=(",", ":"), sort_keys=True)

    summary = clean_summary(raw, MAX_TOOL_SUMMARY_CHARS)
    return f"{display_name} {summary}" if summary else display_name


def _format_tool_result_str(raw: str) -> str | None:
    normalized = raw.replace("\r\n", "\n")
    lines = normalized.split("\n")
    idx = 0
    while idx < len(lines) and (lines[idx].startswith("Created At: ") or lines[idx].startswith("Completed At: ")):
        idx += 1
    trimmed = "\n".join(lines[idx:]).rstrip()
    if not trimmed:
        return None
    all_lines = trimmed.split("\n")
    out = [clean_text_line(line) for line in all_lines[:MAX_TOOL_RESULT_LINES]]
    if len(all_lines) > MAX_TOOL_RESULT_LINES:
        extra = len(all_lines) - MAX_TOOL_RESULT_LINES
        out.append(i18n.tr_n("… ({n} ligne de plus)", "… ({n} lignes de plus)", extra))
    return "\n".join(out)


def _extract_claude_tool_result(content) -> str | None:
    if isinstance(content, str):
        raw = content
    elif isinstance(content, list):
        parts = []
        for item in content:
            if isinstance(item, dict) and item.get("type") == "text" and isinstance(item.get("text"), str):
                parts.append(item["text"])
        raw = "\n".join(parts)
    else:
        return None
    return _format_tool_result_str(raw)


def _str_field(obj: dict, key: str) -> str:
    value = obj.get(key)
    return value if isinstance(value, str) else ""


def _unwrap_shell_command(command: str) -> str:
    """Commande lisible d'un `command_execution` de Codex : `/bin/bash -lc '…'` devient `…`."""
    try:
        argv = shlex.split(command)
    except ValueError:
        return command
    if len(argv) == 3 and argv[0].rsplit("/", 1)[-1] in ("bash", "sh", "zsh") and argv[1] in ("-lc", "-c"):
        return argv[2]
    return command


def _codex_tool_entry_text(item_type: str, item: dict) -> str | None:
    """Texte d'un appel d'outil de Codex, ou `None` si l'élément n'a rien d'utile à montrer."""
    raw = ""
    if item_type == "command_execution":
        name, raw = "shell", _unwrap_shell_command(_str_field(item, "command"))
    elif item_type == "file_change":
        changes = item.get("changes")
        if not isinstance(changes, list):
            return None
        files = []
        for change in changes:
            if not isinstance(change, dict) or not isinstance(change.get("path"), str):
                continue
            kind = change.get("kind")
            files.append(f"{change['path']} ({kind})" if kind in ("add", "delete") else change["path"])
        name, raw = "edit", ", ".join(files)
    elif item_type == "mcp_tool_call":
        name = f"{_str_field(item, 'server')}.{_str_field(item, 'tool')}"
        if item.get("arguments") is not None:
            raw = json.dumps(item["arguments"], ensure_ascii=False, separators=(",", ":"), sort_keys=True)
    elif item_type == "collab_tool_call":
        name, raw = _str_field(item, "tool"), _str_field(item, "prompt")
    elif item_type == "web_search":
        name, raw = "web_search", _str_field(item, "query")
    elif item_type == "tool_call" and _str_field(item, "tool") != "exec":
        # `exec` ne fait qu'envelopper les autres éléments, qui arrivent à part avec leur détail.
        name = _str_field(item, "tool")
    else:
        return None
    display_name = sanitize_text(name, 80) or "?"
    summary = clean_summary(raw, MAX_TOOL_SUMMARY_CHARS)
    return f"{display_name} {summary}" if summary else display_name


def _agy_failure_reason(result: dict) -> str | None:
    """Raison d'échec portée par le `result` d'agy (crédits épuisés, réseau, interruption…)."""
    if result.get("status") == "SUCCESS":
        return None
    return _format_tool_result_str(_str_field(result, "error"))


def _read_agy_result(path: Path) -> dict | None:
    """Dernier événement `result` d'un flux agy, cherché dans les 2 derniers Mio du journal."""
    try:
        with open(path, "rb") as handle:
            handle.seek(max(0, os.fstat(handle.fileno()).st_size - MAX_INITIAL_LOG_BYTES))
            buf = handle.read(MAX_INITIAL_LOG_BYTES)
    except OSError:
        return None
    for line in reversed(buf.split(b"\n")):
        line = line.strip()
        if not line.startswith(b"{"):
            continue
        try:
            obj = json.loads(line)
        except ValueError:
            continue
        if isinstance(obj, dict) and obj.get("event") == "result" and isinstance(obj.get("result"), dict):
            return obj["result"]
    return None


def _extract_user_request(content: str) -> str:
    start = content.find("<USER_REQUEST>")
    if start != -1:
        after = start + len("<USER_REQUEST>")
        end = content.find("</USER_REQUEST>", after)
        if end != -1:
            content = content[after:end]
    return clean_markdown_text(content).strip()


def _recognise_start(line: bytes) -> tuple[str, dict] | None:
    """Reconnaît le premier événement d'un flux `claude -p`, agy ou `codex exec --json`."""
    line = line.strip()
    if not line.startswith(b"{"):
        return None
    try:
        obj = json.loads(line.decode("utf-8", "replace"))
    except ValueError:
        return None
    if not isinstance(obj, dict):
        return None

    def clean_model(raw) -> str | None:
        return (sanitize_text(raw, 60) or None) if isinstance(raw, str) else None

    if obj.get("type") == "system" and obj.get("subtype") == "init":
        return ("claude-stream", {"model": clean_model(obj.get("model"))})
    if obj.get("type") == "thread.started" and isinstance(obj.get("thread_id"), str):
        return ("codex-stream", {})
    if obj.get("event") == "init" and isinstance(obj.get("conversation_id"), str):
        init_obj = obj.get("init")
        raw_model = init_obj.get("model") if isinstance(init_obj, dict) else None
        return ("agy-init", {"conv_id": obj["conversation_id"], "model": clean_model(raw_model)})
    return None


def _detect_log_start(path: Path, eof_flush: bool) -> tuple[str, dict]:
    """Détecte le format d'un journal générique (§2.2) d'après ses premières lignes : au plus
    `MAX_DETECT_LINES` lignes non vides et `MAX_DETECT_BYTES` depuis l'octet 0.

    Pour `plain`, `settled` indique qu'aucun flux ne commencera plus loin (assez de lignes lues,
    ou agent terminé)."""
    try:
        with open(path, "rb") as handle:
            file_len = os.fstat(handle.fileno()).st_size
            buf = handle.read(MAX_DETECT_BYTES)
    except OSError:
        return ("wait", {})

    lines = buf.split(b"\n")
    if not eof_flush:
        lines.pop()  # dernière ligne sans fin de ligne : lue seulement quand l'agent est terminé
    seen = 0
    for line in lines:
        if not line.strip():
            continue
        start = _recognise_start(line)
        if start is not None:
            return start
        seen += 1
        if seen >= MAX_DETECT_LINES:
            break
    settled = eof_flush or seen >= MAX_DETECT_LINES or file_len > MAX_DETECT_BYTES
    if seen == 0 and not settled:
        return ("wait", {})
    return ("plain", {"settled": settled})


class LogTailer:
    """Lecteur incrémental d'un journal d'agent (2 derniers Mio à l'ouverture, détection automatique,
    décodeurs Claude Code, `claude -p`, agy transcript/flux, `codex exec --json` et texte brut)."""

    def __init__(self, agent: Agent, brain_dir: str | Path | None = None):
        self.log_path = Path(agent.log_path)
        self.active_path = self.log_path
        self.source = agent.source
        self.command = list(agent.command)
        self.brain_dir = default_agy_brain_dir() if brain_dir is None else Path(brain_dir)
        self.offset = 0
        self.initialized = False
        self.partial = b""
        self.has_more = False
        self._skip_line = False
        self.detected_model: str | None = None
        self._mode = "claude-code" if agent.source == "claude" else "undecided"
        self._agy_conv_id: str | None = None
        self._agy_first_seen: float | None = None
        self._seen_prompt = False
        self._last_kind: str | None = None
        self._emitted_tool_steps: set[int] = set()
        self._pending_response: tuple[int, list[str]] | None = None
        self._emitted_items: set[str] = set()
        self._last_error: str | None = None
        self._agy_result_read = False
        # Texte brut provisoire : taille du journal à la dernière détection, tant qu'un flux peut
        # encore commencer après des lignes d'avertissement.
        self._plain_checked_len: int | None = None

    def _reset_state(self) -> None:
        self.offset = 0
        self.initialized = False
        self.partial = b""
        self.has_more = False
        self._skip_line = False
        self.detected_model = None
        self.active_path = self.log_path
        self._mode = "claude-code" if self.source == "claude" else "undecided"
        self._agy_conv_id = None
        self._agy_first_seen = None
        self._seen_prompt = False
        self._last_kind = None
        self._emitted_tool_steps = set()
        self._pending_response = None
        self._emitted_items = set()
        self._last_error = None
        self._agy_result_read = False
        self._plain_checked_len = None

    def _push(self, out: list[LogEntry], kind: str, text: str) -> None:
        self._last_kind = kind
        out.append(LogEntry(kind, text))
        prune_entries(out)

    def _emit_command_prompt(self, out: list[LogEntry]) -> None:
        prompt = prompt_from_command(self.command)
        if prompt is not None:
            self._push(out, "prompt", prompt)

    def _flush_pending_response(self, out: list[LogEntry]) -> None:
        if self._pending_response is None:
            return
        _idx, chunks = self._pending_response
        self._pending_response = None
        cleaned = clean_markdown_text("".join(chunks))
        if cleaned:
            self._push(out, "text", cleaned)

    def read_next(self, eof_flush: bool = False, _now: float | None = None) -> tuple[bool, list[LogEntry]]:
        now = time.monotonic() if _now is None else _now
        reset = False
        if self.initialized:
            try:
                size = self.active_path.stat().st_size
                if size < self.offset:
                    reset = True
                    self._reset_state()
            except OSError:
                pass

        out: list[LogEntry] = []
        try:
            log_len = self.log_path.stat().st_size
        except OSError:
            log_len = 0

        # Un flux qui commence après des avertissements : la vue repart de zéro, bien décodée.
        if self._plain_checked_len is not None and (eof_flush or log_len != self._plain_checked_len):
            detected, info = _detect_log_start(self.log_path, eof_flush)
            if detected == "plain":
                self._plain_checked_len = None if info["settled"] else log_len
            elif detected != "wait":
                reset = True
                self._reset_state()

        if self._mode == "undecided":
            detected, info = _detect_log_start(self.log_path, eof_flush)
            if detected == "wait":
                return reset, out
            if detected == "claude-stream":
                self.detected_model = info.get("model")
                self._mode = "claude-stream"
                self._seen_prompt = True
                self._emit_command_prompt(out)
            elif detected == "codex-stream":
                self._mode = "codex-stream"
                self._emit_command_prompt(out)
            elif detected == "agy-init":
                self.detected_model = info.get("model")
                conv_id = info.get("conv_id", "")
                if is_valid_conversation_id(conv_id):
                    self._mode = "agy-pending"
                    self._agy_conv_id = conv_id
                    self._agy_first_seen = now
                else:
                    self._mode = "agy-stream"
                    self._emit_command_prompt(out)
            else:
                self._mode = "plain"
                self._plain_checked_len = None if info["settled"] else log_len
                self._emit_command_prompt(out)

        if self._mode == "agy-pending":
            transcript = find_agy_transcript(self.brain_dir, self._agy_conv_id or "")
            if transcript is not None:
                self.active_path = transcript
                self._mode = "agy-transcript"
            elif eof_flush or (self._agy_first_seen is not None and (now - self._agy_first_seen) >= AGY_TRANSCRIPT_WAIT_SECS):
                self.active_path = self.log_path
                self._mode = "agy-stream"
                self._emit_command_prompt(out)
            else:
                return reset, out

        try:
            with open(self.active_path, "rb") as handle:
                size = os.fstat(handle.fileno()).st_size
                start = self.offset if self.initialized else max(0, size - MAX_INITIAL_LOG_BYTES)
                handle.seek(start)
                raw = handle.read(min(MAX_INITIAL_LOG_BYTES, max(0, size - start)))
        except OSError:
            return reset, out

        if not self.initialized and start:
            self._skip_line = True
        self.initialized = True
        self.offset = start + len(raw)
        self.has_more = self.offset < size
        eof_flush = eof_flush and not self.has_more
        if not raw and not eof_flush:
            return reset, out

        buf = self.partial + raw
        self.partial = b""
        pos = 0
        while True:
            end = buf.find(b"\n", pos)
            line = buf[pos:end] if end >= 0 else buf[pos:]
            if self._skip_line:
                self._skip_line = end < 0
            elif len(line) > MAX_INITIAL_LOG_BYTES:
                self._push(out, "plain", i18n.tr("… (ligne de journal trop volumineuse)"))
                self._skip_line = end < 0
            elif end >= 0:
                self._decode_raw_line(line, out)
            else:
                break
            if end < 0:
                line = b""
                break
            pos = end + 1
        remainder = line
        if remainder:
            if eof_flush:
                if self._mode == "plain":
                    self._decode_raw_line(remainder, out)
                else:
                    try:
                        obj = json.loads(remainder.decode("utf-8", "replace").strip())
                    except ValueError:
                        obj = None
                    if isinstance(obj, dict):
                        self._decode_json_obj(obj, out)
                    else:
                        self.partial = remainder
            else:
                self.partial = remainder

        if eof_flush and self._mode == "agy-stream":
            self._flush_pending_response(out)
        if eof_flush and self._mode == "agy-transcript" and not self._agy_result_read:
            # Le transcript ne dit pas pourquoi agy s'est arrêté : seul `output.log` le sait.
            result = _read_agy_result(self.log_path)
            if result is not None:
                self._agy_result_read = True
                self._push_error_once(_agy_failure_reason(result), out)
        return reset, out

    def _decode_raw_line(self, raw_bytes: bytes, out: list[LogEntry]) -> None:
        text = raw_bytes.decode("utf-8", "replace")
        if self._mode == "plain":
            self._push(out, "plain", clean_text_line(text))
            return
        trimmed = text.strip()
        if not trimmed:
            return
        try:
            obj = json.loads(trimmed)
        except ValueError:
            return
        if isinstance(obj, dict):
            self._decode_json_obj(obj, out)

    def _decode_json_obj(self, obj: dict, out: list[LogEntry]) -> None:
        if self._mode == "claude-code":
            self._decode_claude_obj(obj, stream_mode=False, out=out)
        elif self._mode == "claude-stream":
            self._decode_claude_obj(obj, stream_mode=True, out=out)
        elif self._mode == "agy-transcript":
            self._decode_agy_transcript_obj(obj, out)
        elif self._mode == "agy-stream":
            self._decode_agy_stream_obj(obj, out)
        elif self._mode == "codex-stream":
            self._decode_codex_obj(obj, out)

    def _decode_claude_obj(self, obj: dict, *, stream_mode: bool, out: list[LogEntry]) -> None:
        line_type = obj.get("type")
        if not isinstance(line_type, str):
            return
        if line_type == "attachment" or line_type.startswith("api-request"):
            return
        if stream_mode:
            if line_type in ("system", "rate_limit_event", "stream_event"):
                return
            if line_type == "result":
                is_error = obj.get("is_error") is True
                subtype = obj.get("subtype") if isinstance(obj.get("subtype"), str) else ""
                res_str = obj.get("result") if isinstance(obj.get("result"), str) else ""
                if is_error or subtype != "success":
                    text = _format_tool_result_str(res_str) or _format_tool_result_str(subtype)
                    if text is not None:
                        self._push(out, "error", text)
                elif self._last_kind != "text":
                    cleaned = clean_markdown_text(res_str)
                    if cleaned:
                        self._push(out, "text", cleaned)
                return
        msg = obj.get("message")
        if not isinstance(msg, dict):
            return
        content = msg.get("content")
        if line_type == "user":
            if isinstance(content, str):
                cleaned = clean_markdown_text(content)
                if cleaned:
                    if not self._seen_prompt:
                        self._seen_prompt = True
                        self._push(out, "prompt", cleaned)
                    else:
                        self._push(out, "text", cleaned)
            elif isinstance(content, list):
                prompt_started_here = False
                for block in content:
                    if not isinstance(block, dict):
                        continue
                    btype = block.get("type")
                    if btype == "tool_result":
                        text = _extract_claude_tool_result(block.get("content"))
                        if text is not None:
                            self._push(out, "error" if block.get("is_error") is True else "result", text)
                        prompt_started_here = False
                    elif btype == "text" and isinstance(block.get("text"), str):
                        cleaned = clean_markdown_text(block["text"])
                        if cleaned:
                            if not self._seen_prompt:
                                self._seen_prompt = True
                                prompt_started_here = True
                                self._push(out, "prompt", cleaned)
                            elif prompt_started_here and out:
                                out[-1].text += "\n" + cleaned
                            else:
                                self._push(out, "text", cleaned)
        elif line_type == "assistant":
            if isinstance(content, str):
                cleaned = clean_markdown_text(content)
                if cleaned:
                    self._push(out, "text", cleaned)
            elif isinstance(content, list):
                for block in content:
                    if not isinstance(block, dict):
                        continue
                    btype = block.get("type")
                    if btype == "thinking":
                        raw = block.get("thinking") if isinstance(block.get("thinking"), str) else ""
                        self._push(out, "thinking", clean_markdown_text(raw).rstrip())
                    elif btype == "text" and isinstance(block.get("text"), str):
                        cleaned = clean_markdown_text(block["text"])
                        if cleaned:
                            self._push(out, "text", cleaned)
                    elif btype == "tool_use":
                        name = block.get("name") if isinstance(block.get("name"), str) else "?"
                        self._push(out, "tool", _claude_tool_entry_text(name, block.get("input")))

    def _decode_agy_transcript_obj(self, obj: dict, out: list[LogEntry]) -> None:
        step_type = obj.get("type")
        if not isinstance(step_type, str):
            return
        if step_type == "USER_INPUT":
            content = obj.get("content")
            if isinstance(content, str):
                prompt = _extract_user_request(content)
                if prompt:
                    self._push(out, "prompt", prompt)
        elif step_type == "PLANNER_RESPONSE":
            thinking = obj.get("thinking")
            if isinstance(thinking, str):
                cleaned = clean_markdown_text(thinking).rstrip()
                if cleaned:
                    self._push(out, "thinking", cleaned)
            content = obj.get("content")
            if isinstance(content, str):
                cleaned = clean_markdown_text(content).strip()
                if cleaned:
                    self._push(out, "text", cleaned)
            calls = obj.get("tool_calls")
            if isinstance(calls, list):
                for call in calls:
                    if not isinstance(call, dict):
                        continue
                    name = call.get("name") if isinstance(call.get("name"), str) else "?"
                    self._push(out, "tool", agy_tool_entry_text(name, call.get("args")))
        elif step_type == "GENERIC":
            status = obj.get("status") if isinstance(obj.get("status"), str) else ""
            is_ok = status in ("DONE", "RUNNING")
            raw_content = obj.get("content")
            content_text = _format_tool_result_str(raw_content) if isinstance(raw_content, str) else None
            if is_ok:
                if content_text is not None:
                    self._push(out, "result", content_text)
            else:
                err_text = content_text
                if err_text is None and isinstance(obj.get("error"), str):
                    err_text = _format_tool_result_str(obj["error"])
                if err_text is not None:
                    self._push(out, "error", err_text)
        elif step_type == "ERROR_MESSAGE":
            raw_err = obj.get("error")
            if isinstance(raw_err, str):
                err_text = _format_tool_result_str(raw_err)
                if err_text is not None:
                    self._push(out, "error", err_text)

    def _push_error_once(self, text: str | None, out: list[LogEntry]) -> None:
        """Erreur montrée une seule fois : `error` et `turn.failed` de Codex portent souvent le même
        message."""
        if text is None or (self._last_kind == "error" and self._last_error == text):
            return
        if out and out[-1].kind == "error" and out[-1].text == text:
            return
        self._last_error = text
        self._push(out, "error", text)

    def _decode_codex_obj(self, obj: dict, out: list[LogEntry]) -> None:
        """Décode un événement de `codex exec --json`."""
        event = obj.get("type")
        if event == "error":
            self._push_error_once(_format_tool_result_str(_str_field(obj, "message")), out)
            return
        if event == "turn.failed":
            err = obj.get("error")
            message = _str_field(err, "message") if isinstance(err, dict) else ""
            self._push_error_once(_format_tool_result_str(message), out)
            return
        item = obj.get("item")
        if event not in ("item.started", "item.updated", "item.completed") or not isinstance(item, dict):
            return
        item_type = _str_field(item, "type")
        completed = event == "item.completed"
        # Premier événement de cet élément ? Sans identifiant, seule la fin compte.
        item_id = item.get("id")
        if isinstance(item_id, str):
            first_seen = item_id not in self._emitted_items
            self._emitted_items.add(item_id)
        else:
            first_seen = completed

        if item_type in ("agent_message", "reasoning"):
            cleaned = clean_markdown_text(_str_field(item, "text")).strip()
            if completed and cleaned:
                self._push(out, "thinking" if item_type == "reasoning" else "text", cleaned)
        elif item_type == "todo_list":
            # La fin du tour répète la dernière liste : inutile de la montrer deux fois.
            if first_seen or event == "item.updated":
                items = item.get("items")
                tasks = [
                    ("✓" if task.get("completed") is True else "○", clean_summary(task["text"], MAX_TOOL_SUMMARY_CHARS))
                    for task in (items if isinstance(items, list) else [])
                    if isinstance(task, dict) and isinstance(task.get("text"), str)
                ]
                self._push(out, "tool", _format_task_list("todo_list", tasks))
        elif item_type == "error" and item.get("severity") == "warning":
            text = _format_tool_result_str(_str_field(item, "message"))
            if completed and text is not None:
                self._push(out, "plain", text)
        elif item_type == "error":
            self._push_error_once(_format_tool_result_str(_str_field(item, "message")), out)
        else:
            # La requête d'une recherche web n'est connue qu'à la fin.
            if completed if item_type == "web_search" else first_seen:
                text = _codex_tool_entry_text(item_type, item)
                if text is not None:
                    self._push(out, "tool", text)
            if completed:
                self._push_codex_outcome(item, out)

    def _push_codex_outcome(self, item: dict, out: list[LogEntry]) -> None:
        """Résultat d'un appel d'outil terminé de Codex : sortie, erreur, ou à défaut l'état d'échec."""
        status = _str_field(item, "status")
        exit_code = _opt_int(item.get("exit_code"))
        failed = status in ("failed", "declined") or (exit_code is not None and exit_code != 0)
        output = _format_tool_result_str(_str_field(item, "aggregated_output"))
        if output is None:
            result = item.get("result")
            output = _extract_claude_tool_result(result.get("content")) if isinstance(result, dict) else None
        if failed:
            if output is None:
                err = item.get("error")
                output = _format_tool_result_str(_str_field(err, "message")) if isinstance(err, dict) else None
            output = output or _format_tool_result_str(status)
        if output is not None:
            self._push(out, "error" if failed else "result", output)

    def _decode_agy_stream_obj(self, obj: dict, out: list[LogEntry]) -> None:
        event = obj.get("event")
        if not isinstance(event, str):
            return
        if event == "init":
            return
        if event == "step_update":
            su = obj.get("step_update")
            if not isinstance(su, dict):
                return
            step_index = _opt_int(su.get("step_index"))
            state = su.get("state") if isinstance(su.get("state"), str) else ""
            step_type = su.get("step_type") if isinstance(su.get("step_type"), str) else ""

            if self._pending_response is not None and step_index is not None and self._pending_response[0] != step_index:
                self._flush_pending_response(out)

            if step_type == "tool":
                tool_info = su.get("tool_info") if isinstance(su.get("tool_info"), dict) else {}
                name = tool_info.get("name") if isinstance(tool_info.get("name"), str) else None
                if name is None:
                    name = su.get("tool_name") if isinstance(su.get("tool_name"), str) else "?"
                params = tool_info.get("parameters")
                if state == "ACTIVE":
                    if step_index is None or step_index not in self._emitted_tool_steps:
                        if step_index is not None:
                            self._emitted_tool_steps.add(step_index)
                        self._push(out, "tool", agy_tool_entry_text(name, params))
                elif state not in ("", "PENDING", "QUEUED"):
                    if step_index is None or step_index not in self._emitted_tool_steps:
                        if step_index is not None:
                            self._emitted_tool_steps.add(step_index)
                        self._push(out, "tool", agy_tool_entry_text(name, params))
                    is_error = state != "DONE"
                    raw_out = tool_info.get("output")
                    output = _format_tool_result_str(raw_out) if isinstance(raw_out, str) else None
                    if is_error and output is None:
                        for err_src in (tool_info.get("error"), su.get("error")):
                            if isinstance(err_src, str):
                                output = _format_tool_result_str(err_src)
                                if output is not None:
                                    break
                    if output is not None:
                        self._push(out, "error" if is_error else "result", output)
            elif step_type == "agent_response":
                delta = su.get("text_delta")
                if isinstance(delta, str) and delta:
                    idx = step_index if step_index is not None else -1
                    if self._pending_response is not None and self._pending_response[0] == idx:
                        self._pending_response[1].append(delta)
                    else:
                        self._flush_pending_response(out)
                        self._pending_response = (idx, [delta])
                if state != "ACTIVE":
                    self._flush_pending_response(out)
        elif event == "result":
            self._flush_pending_response(out)
            res = obj.get("result")
            if not isinstance(res, dict):
                return
            status = res.get("status") if isinstance(res.get("status"), str) else ""
            response = res.get("response") if isinstance(res.get("response"), str) else ""
            if status != "SUCCESS":
                text = _agy_failure_reason(res) or _format_tool_result_str(response) or _format_tool_result_str(status)
                self._push_error_once(text, out)
            elif self._last_kind != "text":
                cleaned = clean_markdown_text(response)
                if cleaned:
                    self._push(out, "text", cleaned)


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
        ("Antigravity CLI", base / ".gemini" / "config" / "GEMINI.md"),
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
    end = content.find(INSTRUCTIONS_END, start + len(INSTRUCTIONS_START)) if start != -1 else -1
    if start != -1 and end != -1:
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
