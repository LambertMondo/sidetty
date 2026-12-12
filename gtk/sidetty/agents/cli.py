"""Sous-commande `sidetty agent` : lanceur de commandes suivies par le protocole générique (§6).

Ce module n'importe jamais `gi` : il reste utilisable sans dépendances graphiques.
"""

import ctypes
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import threading
import time

from .. import agents, i18n

MAX_CMD_ARGS = 20
MAX_CMD_CHARS = 2000
MAX_PENDING_LOG_BYTES = 65_536
PR_SET_PDEATHSIG = 1

_LIBC = None


def _get_libc():
    global _LIBC
    if _LIBC is None:
        try:
            _LIBC = ctypes.CDLL("libc.so.6", use_errno=True)
        except OSError:
            _LIBC = False
    return _LIBC or None


def _print_usage() -> None:
    print(
        i18n.tr(
            "Usage : sidetty agent [run] [--name NOM] [--tool OUTIL] [--model MODELE] [--project DOSSIER] [--format text|stream-json] -- COMMANDE [ARGS…]\n"
            "        sidetty agent start --name NOM [--tool …] [--model …] [--project …] [--format …] [--pid PID]\n"
            "        sidetty agent finish ID [--exit-code N] [--state succeeded|failed|cancelled]\n"
            "        sidetty agent instructions"
        )
    )


def _find_git_root(start: Path) -> Path | None:
    cur = start
    while True:
        if (cur / ".git").exists():
            return cur
        if cur.parent == cur:
            return None
        cur = cur.parent


def _default_project(cwd: Path) -> Path:
    env_proj = os.environ.get("SIDETTY_PROJECT")
    if env_proj:
        return Path(env_proj)
    root = _find_git_root(cwd)
    return root if root is not None else cwd


def _truncate_command(argv: list[str]) -> list[str]:
    out = []
    used = 0
    for arg in argv[:MAX_CMD_ARGS]:
        if used >= MAX_CMD_CHARS:
            break
        if used + len(arg) <= MAX_CMD_CHARS:
            out.append(arg)
            used += len(arg)
        else:
            out.append(arg[: MAX_CMD_CHARS - used])
            break
    return out


def _mkdir_0700(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        os.mkdir(path, 0o700)
    except FileExistsError:
        pass


def _write_json_atomic(path: Path, data: dict) -> None:
    tmp = path.with_name(path.name + ".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            json.dump(data, handle, indent=2, ensure_ascii=False)
            handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(tmp, 0o600)
        os.replace(tmp, path)
    except Exception:
        try:
            tmp.unlink()
        except OSError:
            pass
        raise


def _update_record(path: Path, state: str, ended_at: str, exit_code: int | None) -> None:
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError("objet JSON attendu")
    data["state"] = state
    data["ended_at"] = ended_at
    if exit_code is not None:
        data["exit_code"] = exit_code
    _write_json_atomic(path, data)


def _build_record(
    agent_id: str,
    name: str,
    tool: str | None,
    model: str | None,
    project: Path,
    cwd: Path,
    command: list[str] | None,
    pid: int | None,
    pid_start: int | None,
    started_at: str,
    log_format: str,
) -> dict:
    return {
        "protocol": 1,
        "id": agent_id,
        "name": agents.sanitize_text(name, 60),
        "tool": agents.sanitize_text(tool, 30) if tool else None,
        "model": agents.sanitize_text(model, 60) if model else None,
        "project": str(project),
        "cwd": str(cwd),
        "command": _truncate_command(command) if command is not None else None,
        "pid": pid,
        "pid_start": pid_start,
        "started_at": started_at,
        "state": "running",
        "ended_at": None,
        "exit_code": None,
        "log": "output.log",
        "log_format": log_format,
    }


def _prepare_agent_dir(agent_id: str) -> tuple[Path, int]:
    root = agents.agents_dir()
    _mkdir_0700(root)
    sub = root / agent_id
    _mkdir_0700(sub)
    log_path = sub / "output.log"
    fd = os.open(log_path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
    return sub, fd


class _SharedLog:
    """Journal commun aux flux stdout et stderr de la commande. Chaque flux n'y écrit que des
    lignes entières, pour que la ligne de l'un ne coupe jamais celle de l'autre (une ligne JSON
    coupée serait perdue pour la vue de l'agent). Seule exception, une ligne sans fin qui dépasse
    `MAX_PENDING_LOG_BYTES` s'écrit par morceaux pour borner la mémoire ; tant qu'elle n'est pas
    terminée, les lignes de l'autre flux attendent (dans la même limite)."""

    def __init__(self, file) -> None:
        self.file = file
        self.lock = threading.Lock()
        self._pending: dict[str, bytearray] = {}
        self._ended: set[str] = set()
        self._open_by: str | None = None

    def feed(self, stream: str, data: bytes = b"", end: bool = False) -> None:
        """Ajoute `data` lu sur `stream` (`end` : le flux est fermé) et écrit ce qui peut l'être."""
        with self.lock:
            self._pending.setdefault(stream, bytearray()).extend(data)
            if end:
                self._ended.add(stream)
            # Le flux dont une ligne est entamée passe d'abord : s'il la termine, les autres suivent.
            for name in sorted(self._pending, key=lambda n: n != self._open_by):
                self._flush(name)

    def _flush(self, name: str) -> None:
        buf = self._pending[name]
        if self._open_by not in (None, name) and len(buf) < MAX_PENDING_LOG_BYTES:
            return
        nl = buf.rfind(b"\n")
        if nl != -1:
            self._write(bytes(buf[: nl + 1]))
            del buf[: nl + 1]
            if self._open_by == name:
                self._open_by = None
        if name in self._ended:
            if buf or self._open_by == name:
                self._write(bytes(buf) + b"\n")
                buf.clear()
                if self._open_by == name:
                    self._open_by = None
        elif len(buf) >= MAX_PENDING_LOG_BYTES:
            self._write(bytes(buf))
            buf.clear()
            self._open_by = name

    def _write(self, data: bytes) -> None:
        try:
            self.file.write(data)
            self.file.flush()
        except OSError:
            pass


def _tee_stream(pipe, caller_stream, log: _SharedLog | None, name: str) -> None:
    try:
        while True:
            chunk = pipe.read(4096)
            if not chunk:
                break
            try:
                caller_stream.write(chunk)
                caller_stream.flush()
            except OSError:
                pass
            if log is not None:
                log.feed(name, chunk)
    finally:
        if log is not None:
            log.feed(name, end=True)
        try:
            pipe.close()
        except OSError:
            pass


def _next_opt(args: list[str], index: int, opt: str) -> tuple[str | None, int]:
    if index + 1 >= len(args):
        sys.stderr.write(i18n.tr("agent : valeur manquante pour {opt}", opt=opt) + "\n")
        return None, index
    return args[index + 1], index + 1


def _parse_format(val: str) -> str | None:
    if val in ("text", "stream-json"):
        return val
    sys.stderr.write(i18n.tr("agent : format inconnu « {val} » (attendu : text ou stream-json)", val=val) + "\n")
    return None


def run(args: list[str]) -> int:
    """Point d'entrée principal pour `sidetty agent …`."""
    if not args:
        _print_usage()
        return 2
    sub = args[0]
    if sub in ("-h", "--help"):
        _print_usage()
        return 0
    if sub == "instructions":
        print(agents.INSTRUCTIONS_TEXT)
        return 0
    if sub == "start":
        return _cmd_start(args[1:])
    if sub == "finish":
        return _cmd_finish(args[1:])
    if sub == "run":
        return _cmd_run(args[1:])
    return _cmd_run(args)


def _cmd_run(args: list[str]) -> int:
    name = None
    tool = None
    model = None
    project = None
    log_format = "text"
    command: list[str] = []

    i = 0
    while i < len(args):
        arg = args[i]
        if arg == "--":
            command = args[i + 1 :]
            break
        if not arg.startswith("-"):
            command = args[i:]
            break
        if arg in ("-h", "--help"):
            _print_usage()
            return 0
        if arg == "--name":
            val, i = _next_opt(args, i, "--name")
            if val is None:
                return 2
            name = val
        elif arg == "--tool":
            val, i = _next_opt(args, i, "--tool")
            if val is None:
                return 2
            tool = val
        elif arg == "--model":
            val, i = _next_opt(args, i, "--model")
            if val is None:
                return 2
            model = val
        elif arg == "--project":
            val, i = _next_opt(args, i, "--project")
            if val is None:
                return 2
            project = Path(val)
        elif arg == "--format":
            val, i = _next_opt(args, i, "--format")
            if val is None:
                return 2
            fmt = _parse_format(val)
            if fmt is None:
                return 2
            log_format = fmt
        else:
            sys.stderr.write(i18n.tr("agent : option inconnue « {opt} »", opt=arg) + "\n")
            return 2
        i += 1

    if not command:
        sys.stderr.write(i18n.tr("agent : aucune commande fournie (utilise -- COMMANDE)") + "\n")
        return 2

    cwd = Path.cwd()
    if project is not None:
        try:
            project_path = project.resolve()
        except OSError:
            project_path = project
    else:
        project_path = _default_project(cwd)

    prog_name = os.path.basename(command[0]) or command[0]
    final_name = name if name is not None else prog_name
    final_tool = tool if tool is not None else prog_name

    now = int(time.time())
    agent_id = agents.generate_agent_id(now)
    started_at = agents.format_rfc3339_utc(now)

    record_path = None
    log_file = None
    shared_log = None
    try:
        sub_dir, fd = _prepare_agent_dir(agent_id)
        record_path = sub_dir / "agent.json"
        log_file = os.fdopen(fd, "wb")
        shared_log = _SharedLog(log_file)
    except OSError as exc:
        sys.stderr.write(i18n.tr("agent : impossible d'enregistrer l'agent ({err})", err=exc) + "\n")

    parent_pid = os.getpid()
    libc = _get_libc()

    def _set_pdeathsig():
        if libc is not None:
            libc.prctl(PR_SET_PDEATHSIG, signal.SIGTERM, 0, 0, 0)
            if os.getppid() != parent_pid:
                os.kill(os.getpid(), signal.SIGTERM)

    caught = {"sig": 0}
    child_ref = {"proc": None}
    previous_handlers = {}

    def _relay(signum, _frame):
        caught["sig"] = signum
        proc = child_ref["proc"]
        if proc is not None and proc.poll() is None:
            try:
                os.kill(proc.pid, signum)
            except OSError:
                pass

    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        previous_handlers[sig] = signal.signal(sig, _relay)

    try:
        proc = subprocess.Popen(
            command,
            stdin=None,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            preexec_fn=_set_pdeathsig,
        )
    except OSError as exc:
        for sig, prev in previous_handlers.items():
            signal.signal(sig, prev)
        if log_file is not None:
            log_file.close()
        if record_path is not None:
            shutil.rmtree(record_path.parent, ignore_errors=True)
        sys.stderr.write(i18n.tr("agent : impossible de lancer « {cmd} » : {err}", cmd=command[0], err=exc) + "\n")
        return 127 if isinstance(exc, FileNotFoundError) else 126

    child_ref["proc"] = proc
    if caught["sig"]:
        try:
            os.kill(proc.pid, caught["sig"])
        except OSError:
            pass

    pid_start = agents.read_pid_start(proc.pid)
    if record_path is not None:
        rec = _build_record(
            agent_id=agent_id,
            name=final_name,
            tool=final_tool,
            model=model,
            project=project_path,
            cwd=cwd,
            command=command,
            pid=proc.pid,
            pid_start=pid_start,
            started_at=started_at,
            log_format=log_format,
        )
        try:
            _write_json_atomic(record_path, rec)
        except OSError as exc:
            sys.stderr.write(i18n.tr("agent : impossible d'enregistrer l'agent ({err})", err=exc) + "\n")

    t_out = threading.Thread(
        target=_tee_stream,
        args=(proc.stdout, sys.stdout.buffer, shared_log, "stdout"),
        daemon=True,
    )
    t_err = threading.Thread(
        target=_tee_stream,
        args=(proc.stderr, sys.stderr.buffer, shared_log, "stderr"),
        daemon=True,
    )
    t_out.start()
    t_err.start()

    rc = proc.wait()
    for sig, prev in previous_handlers.items():
        signal.signal(sig, prev)
    t_out.join()
    t_err.join()
    if log_file is not None:
        log_file.close()

    if rc < 0:
        sig = -rc
        exit_code = 128 + sig
        state = "cancelled" if sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP) else "failed"
    else:
        exit_code = rc
        if rc == 0:
            state = "succeeded"
        elif caught["sig"] in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP) and rc == 128 + caught["sig"]:
            state = "cancelled"
        else:
            state = "failed"

    if record_path is not None:
        try:
            _update_record(record_path, state, agents.format_rfc3339_utc(int(time.time())), exit_code)
        except (OSError, ValueError):
            pass

    return exit_code


def _cmd_start(args: list[str]) -> int:
    name = None
    tool = None
    model = None
    project = None
    log_format = "text"
    pid = None

    i = 0
    while i < len(args):
        arg = args[i]
        if arg in ("-h", "--help"):
            _print_usage()
            return 0
        if arg == "--name":
            val, i = _next_opt(args, i, "--name")
            if val is None:
                return 2
            name = val
        elif arg == "--tool":
            val, i = _next_opt(args, i, "--tool")
            if val is None:
                return 2
            tool = val
        elif arg == "--model":
            val, i = _next_opt(args, i, "--model")
            if val is None:
                return 2
            model = val
        elif arg == "--project":
            val, i = _next_opt(args, i, "--project")
            if val is None:
                return 2
            project = Path(val)
        elif arg == "--format":
            val, i = _next_opt(args, i, "--format")
            if val is None:
                return 2
            fmt = _parse_format(val)
            if fmt is None:
                return 2
            log_format = fmt
        elif arg == "--pid":
            val, i = _next_opt(args, i, "--pid")
            if val is None:
                return 2
            try:
                parsed = int(val)
                if parsed <= 0:
                    raise ValueError
                pid = parsed
            except ValueError:
                sys.stderr.write(i18n.tr("agent : entier invalide pour {opt} : {val}", opt="--pid", val=val) + "\n")
                return 2
        else:
            sys.stderr.write(i18n.tr("agent : option inconnue « {opt} »", opt=arg) + "\n")
            return 2
        i += 1

    if not name or not name.strip():
        sys.stderr.write(i18n.tr("agent : --name est obligatoire pour start") + "\n")
        return 2

    cwd = Path.cwd()
    if project is not None:
        try:
            project_path = project.resolve()
        except OSError:
            project_path = project
    else:
        project_path = _default_project(cwd)

    now = int(time.time())
    agent_id = agents.generate_agent_id(now)
    started_at = agents.format_rfc3339_utc(now)
    pid_start = agents.read_pid_start(pid) if pid is not None else None

    try:
        sub_dir, fd = _prepare_agent_dir(agent_id)
        os.close(fd)
        rec = _build_record(
            agent_id=agent_id,
            name=name,
            tool=tool,
            model=model,
            project=project_path,
            cwd=cwd,
            command=None,
            pid=pid,
            pid_start=pid_start,
            started_at=started_at,
            log_format=log_format,
        )
        _write_json_atomic(sub_dir / "agent.json", rec)
    except OSError as exc:
        sys.stderr.write(i18n.tr("agent : impossible d'enregistrer l'agent ({err})", err=exc) + "\n")
        return 1

    log_path = (sub_dir / "output.log").resolve()
    print(f"{agent_id}\t{log_path}")
    return 0


def _cmd_finish(args: list[str]) -> int:
    agent_id = None
    exit_code = None
    state = None

    i = 0
    while i < len(args):
        arg = args[i]
        if arg in ("-h", "--help"):
            _print_usage()
            return 0
        if arg == "--exit-code":
            val, i = _next_opt(args, i, "--exit-code")
            if val is None:
                return 2
            try:
                exit_code = int(val)
            except ValueError:
                sys.stderr.write(i18n.tr("agent : entier invalide pour {opt} : {val}", opt="--exit-code", val=val) + "\n")
                return 2
        elif arg == "--state":
            val, i = _next_opt(args, i, "--state")
            if val is None:
                return 2
            if val not in ("succeeded", "failed", "cancelled"):
                sys.stderr.write(
                    i18n.tr("agent : état inconnu « {val} » (attendu : succeeded, failed ou cancelled)", val=val) + "\n"
                )
                return 2
            state = val
        elif arg.startswith("-"):
            sys.stderr.write(i18n.tr("agent : option inconnue « {opt} »", opt=arg) + "\n")
            return 2
        else:
            if agent_id is None:
                agent_id = arg
            else:
                sys.stderr.write(i18n.tr("agent : option inconnue « {opt} »", opt=arg) + "\n")
                return 2
        i += 1

    if not agent_id or not agents.is_safe_log_filename(agent_id):
        sys.stderr.write(i18n.tr("agent : identifiant manquant ou invalide pour finish") + "\n")
        return 2

    if state is None:
        state = "succeeded" if (exit_code is None or exit_code == 0) else "failed"

    json_path = agents.agents_dir() / agent_id / "agent.json"
    try:
        _update_record(json_path, state, agents.format_rfc3339_utc(int(time.time())), exit_code)
    except (OSError, ValueError) as exc:
        sys.stderr.write(i18n.tr("agent : impossible de mettre à jour la fiche ({err})", err=exc) + "\n")
        return 1
    return 0
