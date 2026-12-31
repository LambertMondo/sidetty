"""Tests du module agents et du lanceur CLI `sidetty agent` (sans dépendance gi)."""

import json
import os
from pathlib import Path
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
import unittest

from sidetty.agents import cli as agent_cli
from sidetty import agents, i18n

REPO_ROOT = Path(__file__).resolve().parents[2]
FIXTURES_ROOT = REPO_ROOT / "tests" / "fixtures" / "agents"
GTK_ROOT = REPO_ROOT / "gtk"
TUI_BIN = REPO_ROOT / "tui" / "target" / "debug" / "sidetty-tui"


def _copy_templated(src: Path, dst: Path, root_str: str, enc_proj: str, alive_pid: int, alive_start: int):
    dst.mkdir(parents=True, exist_ok=True)
    for entry in src.iterdir():
        name = entry.name.replace("__PROJ__", enc_proj)
        target = dst / name
        if entry.is_dir():
            _copy_templated(entry, target, root_str, enc_proj, alive_pid, alive_start)
        else:
            raw = entry.read_bytes()
            try:
                text = raw.decode("utf-8")
                text = (
                    text.replace("{ROOT}", root_str)
                    .replace("{ALIVE_PID}", str(alive_pid))
                    .replace("{ALIVE_PID_START}", str(alive_start))
                )
                target.write_text(text, encoding="utf-8")
            except UnicodeDecodeError:
                target.write_bytes(raw)


def _serialize_entries(entries):
    out = []
    for entry in entries:
        lines = entry.text.split("\n")
        out.append(f"{entry.kind}|{lines[0]}")
        for rest in lines[1:]:
            out.append(f"+|{rest}")
    return out


def _make_test_agent(source: str, log_path: Path, command: list[str] | None = None):
    return agents.Agent(
        key="test:1",
        id="test-1",
        source=source,
        name="Test",
        tool="test",
        agent_type=None,
        model=None,
        project="/p",
        cwd=None,
        state="running",
        started_at=1_800_000_000,
        ended_at=None,
        last_activity=1_800_000_000,
        exit_code=None,
        log_path=str(log_path),
        log_format="text",
        command=list(command or []),
    )


def _set_mtime(path: Path, secs: int):
    os.utime(path, (secs, secs))


class AgentsModelTest(unittest.TestCase):
    def setUp(self):
        self._saved_lang = i18n._lang
        i18n.init("fr")

    def tearDown(self):
        i18n._lang = self._saved_lang

    def test_rfc3339_and_agent_id(self):
        self.assertEqual(agents.format_rfc3339_utc(0), "1970-01-01T00:00:00Z")
        ts = agents.parse_rfc3339("2026-11-27T20:15:30Z")
        self.assertIsNotNone(ts)
        self.assertEqual(agents.format_rfc3339_utc(ts), "2026-11-27T20:15:30Z")
        self.assertEqual(agents.parse_rfc3339("2026-11-27T20:15:30.748Z"), ts)
        self.assertEqual(agents.parse_rfc3339("2026-11-27T21:15:30+01:00"), ts)
        self.assertEqual(agents.parse_rfc3339("2026-11-27T18:15:30.999-02:00"), ts)
        self.assertIsNone(agents.parse_rfc3339("2025-02-29T12:00:00Z"))
        self.assertIsNone(agents.parse_rfc3339("invalide"))

        agent_id = agents.generate_agent_id(ts)
        self.assertTrue(agent_id.startswith("20261127T201530Z-"))
        suffix = agent_id.split("-", 1)[1]
        self.assertEqual(len(suffix), 6)
        self.assertTrue(all(c in "0123456789abcdef" for c in suffix))

    def test_proc_stat_with_parens_and_liveness(self):
        stat_line = "12345 (mon ) (prog test) S 1 12345 12345 0 -1 4194304 100 0 0 0 1 2 0 0 20 0 1 0 98765432 1000 50"
        self.assertEqual(agents.parse_proc_stat(stat_line), ("S", 98765432))
        pid = os.getpid()
        start = agents.read_pid_start(pid)
        self.assertIsNotNone(start)
        self.assertTrue(agents.is_pid_alive(pid, start))
        self.assertFalse(agents.is_pid_alive(pid, start + 1))
        self.assertFalse(agents.is_pid_alive(99999999, None))

    def test_shared_fixtures_discovery_states_and_rendering(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            proj = root / "proj"
            proj_sub = proj / "sub"
            proj_other = root / "proj-other"
            proj_sub.mkdir(parents=True)
            proj_other.mkdir(parents=True)

            my_pid = os.getpid()
            my_start = agents.read_pid_start(my_pid)
            enc = agents.encode_claude_path(proj)
            claude_dst = root / "claude"
            generic_dst = root / "generic"
            _copy_templated(FIXTURES_ROOT / "claude", claude_dst, str(root), enc, my_pid, my_start)
            _copy_templated(FIXTURES_ROOT / "generic", generic_dst, str(root), enc, my_pid, my_start)

            now = agents.parse_rfc3339("2026-11-27T20:05:00Z")
            subagents = claude_dst / "projects" / enc / "sess-1" / "subagents"
            _set_mtime(subagents / "agent-running.meta.json", now - 30)
            _set_mtime(subagents / "agent-running.jsonl", now - 10)
            _set_mtime(subagents / "agent-finished.meta.json", now - 60)
            _set_mtime(subagents / "agent-finished.jsonl", now - 60)
            _set_mtime(subagents / "agent-stopped.meta.json", now - 120)
            _set_mtime(subagents / "agent-stopped.jsonl", now - 120)
            _set_mtime(subagents / "agent-stale.meta.json", now - 1200)
            _set_mtime(subagents / "agent-stale.jsonl", now - 1200)
            _set_mtime(subagents, now - 10)
            _set_mtime(claude_dst / "projects" / f"{enc}-other" / "sess-2" / "subagents", now - 10)

            claude = agents.scan_claude_agents(claude_dst, [str(proj)], now)
            by_id = {a.id: a for a in claude}
            self.assertEqual(set(by_id.keys()), {"running", "finished", "stopped", "stale"})
            self.assertEqual(by_id["running"].state, "running")
            self.assertEqual(by_id["finished"].state, "succeeded")
            self.assertEqual(by_id["stopped"].state, "cancelled")
            self.assertEqual(by_id["stale"].state, "stale")

            # Projets imbriqués : le plus profond l'emporte.
            nested = agents.scan_claude_agents(claude_dst, [str(proj), str(proj_sub)], now)
            fin = next(a for a in nested if a.id == "finished")
            self.assertEqual(fin.project, str(proj_sub))

            # Balayage limité au projet actif : le rattachement tient compte des autres projets
            # ouverts (l'agent du sous-projet ne remonte pas dans le projet parent).
            scoped = agents.scan_claude_agents(claude_dst, [str(proj)], now, [str(proj), str(proj_sub)])
            self.assertEqual(
                sorted(a.id for a in scoped),
                sorted(a.id for a in nested if a.project == str(proj)),
            )
            self.assertTrue(all(a.project == str(proj) for a in scoped))

            # Protocole générique : tolérant et sécurisé.
            generic = agents.scan_generic_agents(generic_dst, [str(proj)], now)
            g_by_id = {a.id: a for a in generic}
            self.assertEqual(
                set(g_by_id.keys()),
                {
                    "20261127T200000Z-a1b2c3",
                    "20261127T195500Z-b2c3d4",
                    "20261127T195000Z-c3d4e5",
                    "20261127T194500Z-d4e5f6",
                    "20261127T194000Z-e5f601",
                },
            )
            self.assertEqual(g_by_id["20261127T200000Z-a1b2c3"].state, "running")
            self.assertEqual(g_by_id["20261127T195500Z-b2c3d4"].state, "succeeded")
            self.assertEqual(g_by_id["20261127T195000Z-c3d4e5"].state, "failed")
            self.assertEqual(g_by_id["20261127T194500Z-d4e5f6"].state, "cancelled")
            self.assertEqual(g_by_id["20261127T194000Z-e5f601"].state, "interrupted")

            # Rendu identique aux fichiers expected/*.txt partagés.
            empty_brain = root / "empty-brain"
            empty_brain.mkdir()
            for agent, eof_flush, exp_path in (
                (by_id["running"], False, FIXTURES_ROOT / "expected" / "claude-running.txt"),
                (by_id["finished"], True, FIXTURES_ROOT / "expected" / "claude-finished.txt"),
                (g_by_id["20261127T200000Z-a1b2c3"], False, FIXTURES_ROOT / "expected" / "generic-running.txt"),
            ):
                tailer = agents.LogTailer(agent, brain_dir=empty_brain)
                reset, entries = tailer.read_next(eof_flush=eof_flush)
                self.assertFalse(reset)
                exp = exp_path.read_text(encoding="utf-8").splitlines()
                self.assertEqual(_serialize_entries(entries), exp, f"rendu différent pour {exp_path.name}")

            # Nouveaux cas de conversation (lus via scan_generic_agents sur agent.json).
            conv_dst = root / "conversations"
            _copy_templated(FIXTURES_ROOT / "conversations", conv_dst, str(root), enc, my_pid, my_start)
            conv_agents = agents.scan_generic_agents(conv_dst, [str(proj)], now)
            c_by_id = {a.id: a for a in conv_agents}

            # claude -p stream-json
            cs_tailer = agents.LogTailer(c_by_id["20261127T201500Z-c1a0d0"], brain_dir=empty_brain)
            cs_reset, cs_entries = cs_tailer.read_next(eof_flush=True)
            self.assertFalse(cs_reset)
            self.assertEqual(cs_tailer.detected_model, "claude-example-model")
            cs_exp = (FIXTURES_ROOT / "conversations" / "expected" / "claude-stream.txt").read_text(encoding="utf-8").splitlines()
            self.assertEqual(_serialize_entries(cs_entries), cs_exp)

            # agy stream-json (sans transcript : repli sur le flux)
            as_tailer = agents.LogTailer(c_by_id["20261127T202000Z-a9e0a1"], brain_dir=empty_brain)
            as_reset, as_entries = as_tailer.read_next(eof_flush=True)
            self.assertFalse(as_reset)
            self.assertEqual(as_tailer.detected_model, "example-gemini-model")
            as_exp = (FIXTURES_ROOT / "conversations" / "expected" / "agy-stream.txt").read_text(encoding="utf-8").splitlines()
            self.assertEqual(_serialize_entries(as_entries), as_exp)

            # Flux précédés d'avertissements : `codex exec --json`, et agy avec une option refusée.
            for aid, name, model in (
                ("20261127T204000Z-c0dec0", "codex-stream", None),
                ("20261127T204500Z-a9e0a2", "agy-warning", "example-gemini-model"),
            ):
                tailer = agents.LogTailer(c_by_id[aid], brain_dir=empty_brain)
                reset, entries = tailer.read_next(eof_flush=True)
                self.assertFalse(reset)
                self.assertEqual(tailer.detected_model, model)
                exp = (FIXTURES_ROOT / "conversations" / "expected" / f"{name}.txt").read_text(encoding="utf-8").splitlines()
                self.assertEqual(_serialize_entries(entries), exp, f"rendu différent pour {name}")

            # agy transcript_full.jsonl
            at_tailer = agents.LogTailer(c_by_id["20261127T203000Z-b20b20"], brain_dir=conv_dst / "agy-brain")
            at_reset, at_entries = at_tailer.read_next(eof_flush=True)
            self.assertFalse(at_reset)
            self.assertEqual(at_tailer.detected_model, "example-gemini-model")
            at_exp = (FIXTURES_ROOT / "conversations" / "expected" / "agy-transcript.txt").read_text(encoding="utf-8").splitlines()
            self.assertEqual(_serialize_entries(at_entries), at_exp)

    def test_log_backlog_and_oversized_partial_line(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "output.log"
            log.write_bytes(b"ready\n")
            tailer = agents.LogTailer(_make_test_agent("generic", log), brain_dir=Path(tmp))
            tailer.read_next()
            with log.open("ab") as handle:
                handle.write(b"x" * (2 * agents.MAX_INITIAL_LOG_BYTES + 1) + b"\nnext")
            self.assertEqual(tailer.read_next(eof_flush=True)[1], [])
            self.assertTrue(tailer.has_more)
            self.assertEqual(len(tailer.read_next(eof_flush=True)[1]), 1)
            self.assertFalse(tailer.partial)
            self.assertEqual([e.text for e in tailer.read_next(eof_flush=True)[1]], ["next"])
            self.assertFalse(tailer.has_more)

    def test_incremental_tailer_and_partial_line(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "agent.jsonl"
            log.write_text(
                '{"type":"user","message":{"content":"Salut"}}\n'
                '{"type":"assistant","message":{"content":[{"type":"text","text":"part',
                encoding="utf-8",
            )
            agent = _make_test_agent("claude", log)
            tailer = agents.LogTailer(agent, brain_dir=Path(tmp) / "brain")
            reset, first = tailer.read_next(eof_flush=False)
            self.assertFalse(reset)
            self.assertEqual(len(first), 1)
            self.assertEqual(first[0].kind, "prompt")
            self.assertEqual(first[0].text, "Salut")
            self.assertTrue(tailer.partial)

            with open(log, "ab") as handle:
                handle.write(b'ie 2"}]}}\n')
            reset2, second = tailer.read_next(eof_flush=False)
            self.assertFalse(reset2)
            self.assertEqual(len(second), 1)
            self.assertEqual(second[0].kind, "text")
            self.assertEqual(second[0].text, "partie 2")
            self.assertEqual(tailer.partial, b"")

    def test_prompt_from_command_selection_rules(self):
        self.assertEqual(
            agents.prompt_from_command(["claude", "-p", "court ici", "--opt avec espace", "Une consigne nettement plus longue"]),
            "Une consigne nettement plus longue",
        )
        self.assertIsNone(agents.prompt_from_command(["un programme", "exec", "relire", "-x a b"]))
        self.assertIsNone(agents.prompt_from_command([]))
        self.assertEqual(agents.prompt_from_command(["tool", "un deux", "ab cdef"]), "un deux")

    def test_claude_stream_result_error_and_fallback_text(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            log1 = base / "err.log"
            log1.write_text(
                '{"type":"system","subtype":"init","model":"claude-example-model"}\n'
                '{"type":"result","subtype":"error_max_turns","is_error":true,"result":"Limite atteinte"}\n',
                encoding="utf-8",
            )
            t1 = agents.LogTailer(_make_test_agent("generic", log1), brain_dir=base / "brain")
            _, e1 = t1.read_next(eof_flush=True)
            self.assertEqual(e1, [agents.LogEntry("error", "Limite atteinte")])

            log2 = base / "err2.log"
            log2.write_text(
                '{"type":"system","subtype":"init","model":"claude-example-model"}\n'
                '{"type":"result","subtype":"error_during_execution","is_error":false}\n',
                encoding="utf-8",
            )
            t2 = agents.LogTailer(_make_test_agent("generic", log2), brain_dir=base / "brain")
            _, e2 = t2.read_next(eof_flush=True)
            self.assertEqual(e2, [agents.LogEntry("error", "error_during_execution")])

            log3 = base / "ok.log"
            log3.write_text(
                '{"type":"system","subtype":"init","model":"claude-example-model"}\n'
                '{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"a.rs"}}]}}\n'
                '{"type":"result","subtype":"success","is_error":false,"result":"Tout est bon."}\n',
                encoding="utf-8",
            )
            t3 = agents.LogTailer(_make_test_agent("generic", log3), brain_dir=base / "brain")
            _, e3 = t3.read_next(eof_flush=True)
            self.assertEqual(e3, [agents.LogEntry("tool", "Read a.rs"), agents.LogEntry("text", "Tout est bon.")])

    def test_agy_stream_deltas_step_switch_and_tool_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            log = base / "output.log"
            log.write_text(
                '{"event":"init","conversation_id":"bad/id","init":{"model":"example-gemini-model"}}\n'
                '{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"Bon',
                encoding="utf-8",
            )
            tailer = agents.LogTailer(_make_test_agent("generic", log), brain_dir=base / "brain")
            _, e1 = tailer.read_next(eof_flush=False)
            self.assertEqual(e1, [])
            self.assertEqual(tailer.detected_model, "example-gemini-model")

            with open(log, "ab") as handle:
                handle.write(
                    b'jour "}}\n'
                    b'{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"monde"}}\n'
                    b'{"event":"step_update","step_update":{"step_index":2,"state":"ERROR","step_type":"tool","tool_info":{"name":"run_command","parameters":{"CommandLine":"false"},"output":"echec"}}}\n'
                )
            _, e2 = tailer.read_next(eof_flush=False)
            self.assertEqual(
                e2,
                [
                    agents.LogEntry("text", "Bonjour monde"),
                    agents.LogEntry("tool", "run_command false"),
                    agents.LogEntry("error", "echec"),
                ],
            )

    def test_agy_transcript_fallback_wait_and_security(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            brain = base / "brain"
            brain.mkdir()

            # 1. Repli sur transcript.jsonl
            conv = "00000000-0000-4000-8000-0000000000c9"
            logs_dir = brain / conv / ".system_generated" / "logs"
            logs_dir.mkdir(parents=True)
            (logs_dir / "transcript.jsonl").write_text(
                '{"step_index":0,"type":"USER_INPUT","content":"Consigne courte"}\n',
                encoding="utf-8",
            )
            log1 = base / "o1.log"
            log1.write_text(f'{{"event":"init","conversation_id":"{conv}"}}\n', encoding="utf-8")
            t1 = agents.LogTailer(_make_test_agent("generic", log1, ["agy", "ignorée ici"]), brain_dir=brain)
            _, e1 = t1.read_next(eof_flush=False)
            self.assertEqual(e1, [agents.LogEntry("prompt", "Consigne courte")])

            # 2. Attente puis repli sur le flux (10 s ou eof_flush)
            log2 = base / "o2.log"
            log2.write_text(
                '{"event":"init","conversation_id":"00000000-0000-4000-8000-0000000000d0"}\n'
                '{"event":"result","result":{"status":"SUCCESS","response":"Depuis flux"}}\n',
                encoding="utf-8",
            )
            a2 = _make_test_agent("generic", log2, ["agy", "Ma consigne"])
            t2 = agents.LogTailer(a2, brain_dir=brain)
            self.assertEqual(t2.read_next(eof_flush=False, _now=100.0)[1], [])
            self.assertEqual(t2.read_next(eof_flush=False, _now=105.0)[1], [])
            _, e2 = t2.read_next(eof_flush=False, _now=111.0)
            self.assertEqual(e2, [agents.LogEntry("prompt", "Ma consigne"), agents.LogEntry("text", "Depuis flux")])

            t2b = agents.LogTailer(a2, brain_dir=brain)
            _, e2b = t2b.read_next(eof_flush=True, _now=100.0)
            self.assertEqual(e2b, e2)

            # 3. conversation_id invalide (`../x`) : mode flux sans lire hors de brain
            outside = base / "x" / ".system_generated" / "logs"
            outside.mkdir(parents=True)
            (outside / "transcript_full.jsonl").write_text(
                '{"step_index":0,"type":"USER_INPUT","content":"SECRET"}\n',
                encoding="utf-8",
            )
            log3 = base / "o3.log"
            log3.write_text(
                '{"event":"init","conversation_id":"../x"}\n'
                '{"event":"result","result":{"status":"SUCCESS","response":"OK flux"}}\n',
                encoding="utf-8",
            )
            t3 = agents.LogTailer(_make_test_agent("generic", log3), brain_dir=brain)
            _, e3 = t3.read_next(eof_flush=False)
            self.assertEqual(e3, [agents.LogEntry("text", "OK flux")])

            # 4. Lien symbolique sortant du dossier brain : refusé
            secret = base / "secret.jsonl"
            secret.write_text('{"step_index":0,"type":"USER_INPUT","content":"INTERDIT"}\n', encoding="utf-8")
            conv_link = "00000000-0000-4000-8000-0000000000e1"
            link_dir = brain / conv_link / ".system_generated" / "logs"
            link_dir.mkdir(parents=True)
            (link_dir / "transcript_full.jsonl").symlink_to(secret)
            self.assertIsNone(agents.find_agy_transcript(brain, conv_link))

    def test_stream_starting_after_plain_lines_restarts_the_view(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "output.log"

            def append(text):
                with open(log, "a", encoding="utf-8") as handle:
                    handle.write(text)

            append("warning: option ignorée\n")
            agent = _make_test_agent("generic", log, ["codex", "Ma consigne"])
            tailer = agents.LogTailer(agent, brain_dir=Path(tmp) / "brain")
            # Tant qu'aucun flux n'a commencé, le texte s'affiche tel quel, sans attendre.
            r1, e1 = tailer.read_next()
            self.assertFalse(r1)
            self.assertEqual(_serialize_entries(e1), ["prompt|Ma consigne", "plain|warning: option ignorée"])
            self.assertEqual(tailer.read_next(), (False, []))

            # Le flux commence : la vue repart de zéro, décodée, puis continue normalement.
            append('{"type":"thread.started","thread_id":"t"}\n')
            append('{"type":"item.completed","item":{"id":"i0","type":"agent_message","text":"Bonjour"}}\n')
            r2, e2 = tailer.read_next()
            self.assertTrue(r2)
            self.assertEqual(_serialize_entries(e2), ["prompt|Ma consigne", "text|Bonjour"])
            append('{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"Fin"}}\n')
            r3, e3 = tailer.read_next(eof_flush=True)
            self.assertFalse(r3)
            self.assertEqual(_serialize_entries(e3), ["text|Fin"])

            # Au-delà des premières lignes, un journal de texte reste du texte.
            long_log = Path(tmp) / "long.log"
            start = '{"type":"thread.started","thread_id":"t"}\n'
            long_log.write_text("ligne\n" * agents.MAX_DETECT_LINES + start, encoding="utf-8")
            plain = agents.LogTailer(_make_test_agent("generic", long_log), brain_dir=Path(tmp) / "brain")
            _, e4 = plain.read_next(eof_flush=True)
            self.assertEqual([e.kind for e in e4], ["plain"] * (agents.MAX_DETECT_LINES + 1))

    def test_agy_failure_reason_is_shown_with_and_without_transcript(self):
        with tempfile.TemporaryDirectory() as tmp:
            conv = "00000000-0000-4000-8000-0000000000f1"
            log = Path(tmp) / "output.log"
            log.write_text(
                '{"event":"init","conversation_id":"' + conv + '"}\n'
                "error: Crédits épuisés.\n"
                '{"event":"result","result":{"status":"ERROR","response":"Je lis.","error":"Crédits épuisés."}}\n'
                'AGY_ERROR: {"error_code":429}\n',
                encoding="utf-8",
            )
            agent = _make_test_agent("generic", log, ["agy", "Ma consigne"])

            # Sans transcript : la raison, pas toute la réponse.
            brain = Path(tmp) / "brain"
            _, e1 = agents.LogTailer(agent, brain_dir=brain).read_next(eof_flush=True)
            self.assertEqual(_serialize_entries(e1), ["prompt|Ma consigne", "error|Crédits épuisés."])

            # Avec transcript : rien tant que l'agent travaille, puis la raison une seule fois.
            logs_dir = brain / conv / ".system_generated" / "logs"
            logs_dir.mkdir(parents=True)
            (logs_dir / "transcript.jsonl").write_text('{"type":"USER_INPUT","content":"Ma consigne"}\n', encoding="utf-8")
            tailer = agents.LogTailer(agent, brain_dir=brain)
            self.assertEqual(_serialize_entries(tailer.read_next()[1]), ["prompt|Ma consigne"])
            self.assertEqual(_serialize_entries(tailer.read_next(eof_flush=True)[1]), ["error|Crédits épuisés."])
            self.assertEqual(tailer.read_next(eof_flush=True)[1], [])

    def test_instruction_files_include_the_agy_global_rules(self):
        with tempfile.TemporaryDirectory() as tmp:
            rules = Path(tmp) / ".gemini" / "config" / "GEMINI.md"
            rules.parent.mkdir(parents=True)
            self.assertEqual(agents.existing_instruction_files(tmp), [])
            rules.write_text("# Règles\n", encoding="utf-8")
            self.assertEqual(agents.existing_instruction_files(tmp), [("Antigravity CLI", rules)])

    def test_tailer_resets_when_log_shrinks(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            log = base / "output.log"
            log.write_text("première ligne assez longue\ndeuxième ligne assez longue\n", encoding="utf-8")
            tailer = agents.LogTailer(_make_test_agent("generic", log), brain_dir=base / "brain")
            r1, e1 = tailer.read_next(eof_flush=False)
            self.assertFalse(r1)
            self.assertEqual(len(e1), 2)

            log.write_text("court\n", encoding="utf-8")
            r2, e2 = tailer.read_next(eof_flush=False)
            self.assertTrue(r2)
            self.assertEqual(e2, [agents.LogEntry("plain", "court")])

    def test_task_lists_agy_summaries_and_pruning(self):
        steps = [
            {"title": f"Tâche  \n\t{i}", "status": ("done", "in_progress", "pending")[i % 3]}
            for i in range(32)
        ]
        text = agents.agy_tool_entry_text("update_steps", {"steps": steps})
        lines = text.splitlines()
        self.assertEqual(len(lines), 32)
        self.assertEqual(lines[0], "update_steps")
        self.assertEqual(lines[1], "✓ Tâche 0")
        self.assertEqual(lines[2], "▸ Tâche 1")
        self.assertEqual(lines[3], "○ Tâche 2")
        self.assertEqual(lines[31], "… (2 tâches de plus)")

        self.assertEqual(
            agents.agy_tool_entry_text("run", {"Path": "a.rs", "CommandLine": "cargo\n  test", "toolSummary": "x"}),
            "run cargo test",
        )
        self.assertEqual(
            agents.agy_tool_entry_text("custom", {"toolSummary": "Résumé   ici", "other": 1}),
            "custom Résumé ici",
        )
        self.assertEqual(
            agents.agy_tool_entry_text("custom", {"b": 2, "a": 1, "toolAction": "x", "WaitMsBeforeAsync": 5000}),
            'custom {"a":1,"b":2}',
        )
        self.assertEqual(
            agents.agy_tool_entry_text("custom", {"toolAction": "x", "WaitMsBeforeAsync": 100}),
            "custom",
        )

        entries = [agents.LogEntry("plain", f"L{i}") for i in range(5_000)]
        self.assertEqual(agents.prune_entries(entries), 0)
        self.assertEqual(len(entries), 5_000)
        entries.append(agents.LogEntry("plain", "L5000"))
        self.assertEqual(agents.prune_entries(entries), 1_001)
        self.assertEqual(len(entries), 4_000)
        self.assertEqual(entries[0].text, "L1001")
        self.assertEqual(entries[-1].text, "L5000")

    def test_panel_visibility_grace_and_badge(self):
        now = 1_800_000_000

        def mk(aid, state, started, ended=None):
            return agents.Agent(
                key=f"generic:{aid}",
                id=aid,
                source="generic",
                name=aid,
                tool="codex",
                agent_type=None,
                model=None,
                project="/p",
                cwd=None,
                state=state,
                started_at=started,
                ended_at=ended,
                last_activity=ended if ended is not None else started,
                exit_code=None,
                log_path="/p/out.log",
                log_format="text",
            )

        items = [
            mk("old-done", "succeeded", now - 1000, now - 700),
            mk("recent-done", "succeeded", now - 200, now - 60),
            mk("active-1", "running", now - 100),
            mk("active-2", "running", now - 50),
        ]
        self.assertEqual(agents.active_count(items), 2)
        vis = agents.panel_agents(items, now, now)
        self.assertEqual([a.id for a in vis], ["active-2", "active-1", "recent-done"])

        done_only = [mk("just-done", "succeeded", now - 40, now - 5)]
        self.assertEqual(len(agents.panel_agents(done_only, now - 10, now)), 1)
        self.assertEqual(agents.panel_agents(done_only, now - 30, now), [])
        self.assertEqual(agents.panel_agents(done_only, None, now), [])

    def test_cleanup_keeps_alive_deletes_old(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            now = agents.parse_rfc3339("2026-11-27T20:00:00Z")
            my_pid = os.getpid()
            my_start = agents.read_pid_start(my_pid)

            old_done = root / "20261101T100000Z-0a0b0c"
            old_done.mkdir()
            (old_done / "agent.json").write_text(
                json.dumps(
                    {
                        "protocol": 1,
                        "id": "old-done",
                        "name": "Ancien",
                        "project": "/p",
                        "started_at": "2026-11-01T10:00:00Z",
                        "state": "succeeded",
                        "ended_at": "2026-11-01T10:05:00Z",
                        "log": "output.log",
                    }
                ),
                encoding="utf-8",
            )

            recent_done = root / "20261126T100000Z-0a0b0d"
            recent_done.mkdir()
            (recent_done / "agent.json").write_text(
                json.dumps(
                    {
                        "protocol": 1,
                        "id": "recent-done",
                        "name": "Récent",
                        "project": "/p",
                        "started_at": "2026-11-26T10:00:00Z",
                        "state": "succeeded",
                        "ended_at": "2026-11-26T10:05:00Z",
                        "log": "output.log",
                    }
                ),
                encoding="utf-8",
            )

            old_alive = root / "20261101T100000Z-0a0b0e"
            old_alive.mkdir()
            (old_alive / "agent.json").write_text(
                json.dumps(
                    {
                        "protocol": 1,
                        "id": "old-alive",
                        "name": "Vivant",
                        "project": "/p",
                        "started_at": "2026-11-01T10:00:00Z",
                        "state": "running",
                        "pid": my_pid,
                        "pid_start": my_start,
                        "log": "output.log",
                    }
                ),
                encoding="utf-8",
            )
            _set_mtime(old_alive / "agent.json", now - 20 * 86400)

            # Dossier d'agent ancien sans fiche lisible : supprimé.
            old_broken = root / "20261101T100000Z-0a0b0f"
            old_broken.mkdir()
            _set_mtime(old_broken, now - 20 * 86400)
            # Dossier étranger ancien (nom qui n'est pas un identifiant) : jamais touché.
            foreign = root / "Documents"
            foreign.mkdir()
            (foreign / "important.txt").write_text("à garder", encoding="utf-8")
            _set_mtime(foreign, now - 400 * 86400)
            # Lien symbolique au nom d'agent vers un dossier ancien : ni suivi, ni supprimé.
            with tempfile.TemporaryDirectory() as outside:
                _set_mtime(Path(outside), now - 400 * 86400)
                link = root / "20261101T100000Z-0a0b1a"
                link.symlink_to(outside)

                agents.cleanup_agents(root, 7, now)
                self.assertFalse(old_done.exists())
                self.assertTrue(recent_done.exists())
                self.assertTrue(old_alive.exists())
                self.assertFalse(old_broken.exists())
                self.assertTrue((foreign / "important.txt").exists())
                self.assertTrue(link.is_symlink() and Path(outside).exists())

    def test_agent_id_shape(self):
        self.assertTrue(agents.is_agent_id("20261127T201530Z-4f3a9c"))
        self.assertTrue(agents.is_agent_id(agents.generate_agent_id(agents.parse_rfc3339("2026-11-27T20:15:30Z"))))
        for bad in ("Documents", "20261127T201530Z-4F3A9C", "20261127T201530Z-4f3a9c0", "2026112XT201530Z-4f3a9c"):
            self.assertFalse(agents.is_agent_id(bad), bad)

    def test_upsert_instructions_through_symlink_keeps_the_link(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "dotfiles-CLAUDE.md"
            target.write_text("# Règles\n", encoding="utf-8")
            link = Path(tmp) / "CLAUDE.md"
            link.symlink_to(target)
            self.assertEqual(agents.upsert_instructions(link), "appended")
            self.assertTrue(link.is_symlink())
            self.assertIn(agents.INSTRUCTIONS_START, target.read_text(encoding="utf-8"))

    def test_upsert_instructions_idempotent_and_mode(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "CLAUDE.md"
            target.write_text("# Mes règles\n\nRègle 1.\n", encoding="utf-8")
            os.chmod(target, 0o640)

            self.assertEqual(agents.upsert_instructions(target), "appended")
            c1 = target.read_text(encoding="utf-8")
            self.assertIn(agents.INSTRUCTIONS_START, c1)
            self.assertIn(agents.INSTRUCTIONS_END, c1)
            self.assertEqual(stat.S_IMODE(target.stat().st_mode), 0o640)

            self.assertEqual(agents.upsert_instructions(target), "replaced")
            c2 = target.read_text(encoding="utf-8")
            self.assertEqual(c1, c2)
            self.assertEqual(stat.S_IMODE(target.stat().st_mode), 0o640)

            target.write_text(f"Avant\n{agents.INSTRUCTIONS_START}\nancien\n{agents.INSTRUCTIONS_END}\nAprès\n", encoding="utf-8")
            self.assertEqual(agents.upsert_instructions(target), "replaced")
            c3 = target.read_text(encoding="utf-8")
            self.assertTrue(c3.startswith("Avant\n"))
            self.assertTrue(c3.endswith("\nAprès\n"))
            self.assertIn("SIDETTY_AGENT_CMD", c3)
            self.assertNotIn("ancien", c3)

    def test_stop_target_validation_and_decision(self):
        agent = _make_test_agent("claude", Path("/tmp/x.log"))
        agent.pid = 999_999
        agent.pid_start = 123
        with self.assertRaises(agents.StopError) as ctx:
            agents.stop_target(agent)
        self.assertEqual(ctx.exception.code, "not_stoppable")
        self.assertEqual(ctx.exception.message, "Cet agent ne peut pas être arrêté depuis sidetty")

        # Générique sans pid / sans pid_start.
        agent.source = "generic"
        agent.pid = None
        with self.assertRaises(agents.StopError) as ctx:
            agents.stop_target(agent)
        self.assertEqual(ctx.exception.code, "not_stoppable")

        agent.pid = 999_999
        agent.pid_start = None
        with self.assertRaises(agents.StopError) as ctx:
            agents.stop_target(agent)
        self.assertEqual(ctx.exception.code, "not_stoppable")

        # PID hors bornes ou PID de sidetty lui-même.
        my_pid = os.getpid()
        my_start = agents.read_pid_start(my_pid)
        for bad_pid in (0, 1, (1 << 31), my_pid):
            agent.pid = bad_pid
            agent.pid_start = my_start
            with self.assertRaises(agents.StopError) as ctx:
                agents.stop_target(agent)
            self.assertEqual(ctx.exception.code, "not_stoppable", f"pid={bad_pid}")

        # États non running → déjà terminé.
        for st in ("succeeded", "failed", "cancelled", "interrupted", "stale"):
            agent.state = st
            with self.assertRaises(agents.StopError) as ctx:
                agents.stop_target(agent)
            self.assertEqual(ctx.exception.code, "already_finished", f"state={st}")
            self.assertEqual(ctx.exception.message, "L'agent est déjà terminé")

        # Décision selon l'horloge explicite.
        self.assertEqual(agents.stop_decision(None, 100.0), "ask_term")
        self.assertEqual(agents.stop_decision(100.0, 100.0), "already_requested")
        self.assertEqual(agents.stop_decision(100.0, 104.9), "already_requested")
        self.assertEqual(agents.stop_decision(100.0, 105.0), "ask_kill")
        self.assertEqual(agents.stop_decision(100.0, 112.0), "ask_kill")

    def test_stop_agent_real_child_pid_start_and_force(self):
        # 1. Enfant sleep 30 : pid_start faux refusé (toujours vivant), pid_start juste → SIGTERM.
        proc = subprocess.Popen(
            ["sleep", "30"],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            start = agents.read_pid_start(proc.pid)
            self.assertIsNotNone(start)
            agent = _make_test_agent("generic", Path("/tmp/sleep.log"))
            agent.pid = proc.pid
            agent.pid_start = start + 1

            with self.assertRaises(agents.StopError) as ctx:
                agents.stop_agent(agent, force=False)
            self.assertEqual(ctx.exception.code, "already_finished")
            self.assertTrue(agents.is_pid_alive(proc.pid, start))

            agent.pid_start = start
            self.assertEqual(agents.stop_target(agent), proc.pid)
            agents.stop_agent(agent, force=False)
            rc = proc.wait(timeout=3)
            self.assertEqual(rc, -signal.SIGTERM)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=3)

        # 2. Processus qui ignore SIGTERM : force=True envoie SIGKILL.
        proc2 = subprocess.Popen(
            ["sh", "-c", "trap '' TERM; echo pret; exec sleep 30"],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
        )
        try:
            ready = proc2.stdout.readline().strip()
            self.assertEqual(ready, "pret")
            start2 = agents.read_pid_start(proc2.pid)
            self.assertIsNotNone(start2)
            agent2 = _make_test_agent("generic", Path("/tmp/trap.log"))
            agent2.pid = proc2.pid
            agent2.pid_start = start2

            agents.stop_agent(agent2, force=False)
            time.sleep(0.12)
            self.assertIsNone(proc2.poll(), "SIGTERM doit être ignoré")

            agents.stop_agent(agent2, force=True)
            rc2 = proc2.wait(timeout=3)
            self.assertEqual(rc2, -signal.SIGKILL)
        finally:
            if proc2.stdout is not None:
                proc2.stdout.close()
            if proc2.poll() is None:
                proc2.kill()
                proc2.wait(timeout=3)

    def test_refresh_end_entry_follows_a_late_final_state(self):
        agent = _make_test_agent("generic", Path("/tmp/inexistant.log"))
        agent.state = "interrupted"
        entries = [agents.LogEntry("plain", "ligne"), agents.end_line(agent, 0)]
        self.assertEqual(entries[1].text, "? Interrompu")
        agent.state = "cancelled"
        self.assertTrue(agents.refresh_end_entry(entries, agent, 0))
        self.assertEqual(entries[1].text, "■ Arrêté par l'utilisateur")
        self.assertEqual(entries[0].text, "ligne")
        self.assertFalse(agents.refresh_end_entry(entries, agent, 0))
        agent.state = "running"
        self.assertFalse(agents.refresh_end_entry(entries, agent, 0))
        agent.state = "succeeded"
        self.assertFalse(agents.refresh_end_entry([agents.LogEntry("plain", "x")], agent, 0))

    def test_landmarks_helpers(self):
        for kind in ("prompt", "text", "error"):
            self.assertTrue(agents.is_landmark_kind(kind))
        for kind in ("thinking", "tool", "result", "plain", "end"):
            self.assertFalse(agents.is_landmark_kind(kind))

        pos = [0, 12, 35, 60]
        self.assertEqual(agents.jump_landmark(pos, 0, True), 12)
        self.assertEqual(agents.jump_landmark(pos, 12, True), 35)
        self.assertEqual(agents.jump_landmark(pos, 60, True), None)
        self.assertEqual(agents.jump_landmark(pos, 60, False), 35)
        self.assertEqual(agents.jump_landmark(pos, 20, False), 12)
        self.assertEqual(agents.jump_landmark(pos, 0, False), None)
        self.assertEqual(agents.jump_landmark([], 0, True), None)
        self.assertEqual(agents.jump_landmark([10.0, 40.0], 11.0, True, eps=2.0), 40.0)
        self.assertEqual(agents.jump_landmark([10.0, 40.0], 39.0, False, eps=2.0), 10.0)


class AgentCliTest(unittest.TestCase):
    def _run_py_cli(self, agents_dir: Path, args: list[str]) -> subprocess.CompletedProcess:
        env = dict(os.environ)
        env["SIDETTY_AGENTS_DIR"] = str(agents_dir)
        env["PYTHONPATH"] = str(GTK_ROOT)
        return subprocess.run(
            [sys.executable, "-m", "sidetty", *args],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )

    def test_cli_lifecycle_and_parity(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)

            # Échec avec sortie et erreur.
            d_fail = base / "fail"
            res = self._run_py_cli(d_fail, ["agent", "--name", "essai-fail", "--", "sh", "-c", "echo out; echo err >&2; exit 3"])
            self.assertEqual(res.returncode, 3)
            self.assertEqual(res.stdout, "out\n")
            self.assertEqual(res.stderr, "err\n")
            dirs = list(d_fail.iterdir())
            self.assertEqual(len(dirs), 1)
            rec = json.loads((dirs[0] / "agent.json").read_text(encoding="utf-8"))
            self.assertEqual(rec["state"], "failed")
            self.assertEqual(rec["exit_code"], 3)
            log_text = (dirs[0] / "output.log").read_text(encoding="utf-8")
            self.assertIn("out\n", log_text)
            self.assertIn("err\n", log_text)

            # Succès.
            d_ok = base / "ok"
            res_ok = self._run_py_cli(d_ok, ["agent", "run", "--name", "essai-ok", "--", "sh", "-c", "echo ok"])
            self.assertEqual(res_ok.returncode, 0)
            rec_ok = json.loads((next(d_ok.iterdir()) / "agent.json").read_text(encoding="utf-8"))
            self.assertEqual(rec_ok["state"], "succeeded")
            self.assertEqual(rec_ok["exit_code"], 0)

            # Signal SIGTERM → cancelled et 143.
            d_sig = base / "sig"
            res_sig = self._run_py_cli(d_sig, ["agent", "--name", "essai-sig", "--", "sh", "-c", "kill -TERM $$"])
            self.assertEqual(res_sig.returncode, 143)
            rec_sig = json.loads((next(d_sig.iterdir()) / "agent.json").read_text(encoding="utf-8"))
            self.assertEqual(rec_sig["state"], "cancelled")
            self.assertEqual(rec_sig["exit_code"], 143)

            # Dossier non inscriptible : la commande s'exécute quand même.
            ro = base / "not-a-dir"
            ro.write_text("x", encoding="utf-8")
            res_ro = self._run_py_cli(ro, ["agent", "--", "sh", "-c", "echo ok-ro"])
            self.assertEqual(res_ro.returncode, 0)
            self.assertEqual(res_ro.stdout, "ok-ro\n")

            # -h après -- transmis à la commande.
            d_h = base / "dash-h"
            res_h = self._run_py_cli(d_h, ["agent", "--", "echo", "-h"])
            self.assertEqual(res_h.returncode, 0)
            self.assertEqual(res_h.stdout, "-h\n")

            # start puis finish (en préservant les champs inconnus de agent.json).
            d_sf = base / "sf"
            res_s = self._run_py_cli(d_sf, ["agent", "start", "--name", "manuel", "--tool", "demo"])
            self.assertEqual(res_s.returncode, 0)
            agent_id, log_path = res_s.stdout.strip().split("\t", 1)
            self.assertTrue(Path(log_path).is_file())
            sf_json = d_sf / agent_id / "agent.json"
            rec_extra = json.loads(sf_json.read_text(encoding="utf-8"))
            rec_extra["custom_field"] = "keep-me"
            sf_json.write_text(json.dumps(rec_extra), encoding="utf-8")
            res_f = self._run_py_cli(d_sf, ["agent", "finish", agent_id, "--exit-code", "2"])
            self.assertEqual(res_f.returncode, 0)
            rec_sf = json.loads(sf_json.read_text(encoding="utf-8"))
            self.assertEqual(rec_sf["state"], "failed")
            self.assertEqual(rec_sf["exit_code"], 2)
            self.assertEqual(rec_sf["custom_field"], "keep-me")

            # Test §11 avec sleep 1 + exit 3 : état running observé pendant l'exécution, puis failed / 3.
            d_sleep = base / "sleep"
            env_sleep = dict(os.environ, SIDETTY_AGENTS_DIR=str(d_sleep), PYTHONPATH=str(GTK_ROOT))
            proc_sleep = subprocess.Popen(
                [sys.executable, "-m", "sidetty", "agent", "--name", "sleep-test", "--", "sh", "-c", "echo debut; sleep 1; echo fin; exit 3"],
                env=env_sleep,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            )
            saw_running = False
            deadline = time.monotonic() + 3.0
            while time.monotonic() < deadline:
                if d_sleep.is_dir():
                    for sub in d_sleep.iterdir():
                        jp = sub / "agent.json"
                        if jp.is_file():
                            try:
                                if json.loads(jp.read_text(encoding="utf-8")).get("state") == "running":
                                    saw_running = True
                                    break
                            except ValueError:
                                pass
                if saw_running:
                    break
                time.sleep(0.03)
            out_sleep, _err_sleep = proc_sleep.communicate(timeout=5)
            self.assertTrue(saw_running, "l'état running doit être visible pendant sleep 1")
            self.assertEqual(proc_sleep.returncode, 3)
            self.assertEqual(out_sleep, "debut\nfin\n")
            rec_sleep = json.loads((next(d_sleep.iterdir()) / "agent.json").read_text(encoding="utf-8"))
            self.assertEqual(rec_sleep["state"], "failed")
            self.assertEqual(rec_sleep["exit_code"], 3)

            # Relais de signal : SIGTERM envoyé au lanceur est transmis à l'enfant (cancelled, 143).
            d_relay = base / "relay"
            env_relay = dict(os.environ, SIDETTY_AGENTS_DIR=str(d_relay), PYTHONPATH=str(GTK_ROOT))
            proc_relay = subprocess.Popen(
                [sys.executable, "-m", "sidetty", "agent", "--name", "relay-sig", "--", "sleep", "10"],
                env=env_relay,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            )
            try:
                ready = False
                deadline = time.monotonic() + 3.0
                while time.monotonic() < deadline:
                    if d_relay.is_dir() and any((sub / "agent.json").is_file() for sub in d_relay.iterdir()):
                        ready = True
                        break
                    time.sleep(0.025)
                self.assertTrue(ready, "agent.json aurait dû apparaître")
                os.kill(proc_relay.pid, signal.SIGTERM)
                proc_relay.communicate(timeout=5)
            finally:
                if proc_relay.poll() is None:
                    proc_relay.kill()
                    proc_relay.communicate(timeout=5)
            self.assertEqual(proc_relay.returncode, 143)
            rec_relay = json.loads((next(d_relay.iterdir()) / "agent.json").read_text(encoding="utf-8"))
            self.assertEqual(rec_relay["state"], "cancelled")
            self.assertEqual(rec_relay["exit_code"], 143)

            # instructions.
            res_i = self._run_py_cli(d_sf, ["agent", "instructions"])
            self.assertEqual(res_i.returncode, 0)
            self.assertEqual(res_i.stdout.strip(), agents.INSTRUCTIONS_TEXT)

            # Commande introuvable : aucun dossier orphelin laissé dans SIDETTY_AGENTS_DIR.
            d_missing = base / "missing-cmd"
            res_missing = self._run_py_cli(d_missing, ["agent", "--name", "absent", "--", "commande-introuvable-xyz-999"])
            self.assertEqual(res_missing.returncode, 127)
            self.assertEqual(list(d_missing.iterdir()), [])

            # Lien symbolique cassé hors du dossier d'agent : rejeté au balayage.
            d_sym = base / "broken-log-symlink"
            sub = d_sym / "20260417T100000Z-abc123"
            sub.mkdir(parents=True)
            (sub / "output.log").symlink_to(base / "outside-future.log")
            (sub / "agent.json").write_text(
                json.dumps(
                    {
                        "protocol": 1,
                        "id": "20260417T100000Z-abc123",
                        "name": "escape",
                        "project": str(base),
                        "started_at": "2026-04-17T10:00:00Z",
                        "state": "succeeded",
                        "log": "output.log",
                    }
                ),
                encoding="utf-8",
            )
            self.assertEqual(agents.scan_generic_agents(d_sym, [str(base)], 1_776_420_000), [])

            # Marqueur de fin isolé plus haut dans le fichier : le vrai bloc est quand même remplacé.
            instr = base / "STRAY.md"
            instr.write_text(
                f"{agents.INSTRUCTIONS_END}\n# Docs\n{agents.INSTRUCTIONS_START}\nancien\n{agents.INSTRUCTIONS_END}\n",
                encoding="utf-8",
            )
            self.assertEqual(agents.upsert_instructions(instr), "replaced")
            self.assertEqual(instr.read_text(encoding="utf-8").count(agents.INSTRUCTIONS_START), 1)

            # Parité des clés de agent.json entre Python et Rust (si le binaire debug est présent).
            if TUI_BIN.is_file():
                d_rs = base / "rust"
                env_rs = dict(os.environ)
                env_rs["SIDETTY_AGENTS_DIR"] = str(d_rs)
                res_rs = subprocess.run(
                    [str(TUI_BIN), "agent", "--name", "essai-ok", "--", "sh", "-c", "echo ok"],
                    env=env_rs,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(res_rs.returncode, 0)
                rec_rs = json.loads((next(d_rs.iterdir()) / "agent.json").read_text(encoding="utf-8"))
                self.assertEqual(set(rec_ok.keys()), set(rec_rs.keys()))

    def test_stop_agent_integration_with_launcher_marks_cancelled_143(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp).resolve()
            agents_dir = base / "agents"
            proj = base / "proj"
            proj.mkdir()
            env = dict(os.environ, SIDETTY_AGENTS_DIR=str(agents_dir), PYTHONPATH=str(GTK_ROOT))
            proc = subprocess.Popen(
                [sys.executable, "-m", "sidetty", "agent", "--name", "arret-py", "--project", str(proj), "--", "sleep", "30"],
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            )
            try:
                found = None
                deadline = time.monotonic() + 5.0
                while time.monotonic() < deadline:
                    scanned = agents.scan_generic_agents(agents_dir, [str(proj)], int(time.time()))
                    running = [a for a in scanned if a.state == "running" and a.pid is not None]
                    if running:
                        found = running[0]
                        break
                    time.sleep(0.025)
                self.assertIsNotNone(found, "agent.json avec pid aurait dû apparaître")
                agents.stop_agent(found, force=False)
                proc.communicate(timeout=5)
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.communicate(timeout=5)

            self.assertEqual(proc.returncode, 143)
            rec = json.loads((next(agents_dir.iterdir()) / "agent.json").read_text(encoding="utf-8"))
            self.assertEqual(rec["state"], "cancelled")
            self.assertEqual(rec["exit_code"], 143)


class SharedLogTests(unittest.TestCase):
    """Journal commun à stdout et stderr du lanceur : jamais de ligne coupée par l'autre flux."""

    def _log(self):
        import io

        out = io.BytesIO()
        return agent_cli._SharedLog(out), out

    def test_whole_lines_only(self):
        log, out = self._log()
        log.feed("stdout", b"ab")
        log.feed("stderr", b"warn\n")
        log.feed("stdout", b"c\nd")
        self.assertEqual(out.getvalue(), b"warn\nabc\n")
        log.feed("stdout", end=True)
        self.assertEqual(out.getvalue(), b"warn\nabc\nd\n")

    def test_long_line_keeps_other_stream_waiting(self):
        log, out = self._log()
        big = b"x" * agent_cli.MAX_PENDING_LOG_BYTES
        log.feed("stdout", big)
        self.assertEqual(out.getvalue(), big)
        log.feed("stderr", b"warn\n")
        self.assertEqual(out.getvalue(), big)
        log.feed("stdout", b"fin}\n")
        self.assertEqual(out.getvalue(), big + b"fin}\nwarn\n")

    def test_end_closes_open_line_before_other_stream(self):
        log, out = self._log()
        big = b"x" * agent_cli.MAX_PENDING_LOG_BYTES
        log.feed("stdout", big)
        log.feed("stderr", b"warn\n", end=True)
        log.feed("stdout", end=True)
        self.assertEqual(out.getvalue(), big + b"\nwarn\n")


if __name__ == "__main__":
    unittest.main()
