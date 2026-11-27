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
            for log_path, fmt, exp_name in (
                (by_id["running"].log_path, "claude-jsonl", "claude-running.txt"),
                (by_id["finished"].log_path, "claude-jsonl", "claude-finished.txt"),
                (g_by_id["20261127T200000Z-a1b2c3"].log_path, "text", "generic-running.txt"),
            ):
                tailer = agents.LogTailer(log_path, fmt)
                got = [f"{line.kind}|{line.text}" for line in tailer.read_next(eof_flush=False)]
                exp = (FIXTURES_ROOT / "expected" / exp_name).read_text(encoding="utf-8").splitlines()
                self.assertEqual(got, exp, f"rendu différent pour {exp_name}")

    def test_incremental_tailer_and_partial_line(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "agent.jsonl"
            log.write_text(
                '{"type":"user","message":{"content":"Salut"}}\n'
                '{"type":"assistant","message":{"content":[{"type":"text","text":"part',
                encoding="utf-8",
            )
            tailer = agents.LogTailer(log, "claude-jsonl")
            first = tailer.read_next(eof_flush=False)
            self.assertEqual(len(first), 2)
            self.assertEqual(first[0].kind, "prompt")
            self.assertEqual(first[1].text, "Salut")
            self.assertTrue(tailer.partial)

            with open(log, "ab") as handle:
                handle.write(b'ie 2"}]}}\n')
            second = tailer.read_next(eof_flush=False)
            self.assertEqual(len(second), 1)
            self.assertEqual(second[0].text, "partie 2")
            self.assertEqual(tailer.partial, b"")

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


if __name__ == "__main__":
    unittest.main()
