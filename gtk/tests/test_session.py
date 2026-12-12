"""Tests unitaires de la restauration de session, de restore_session et du redimensionnement (sans gi)."""

import json
from pathlib import Path
import tempfile
import unittest

from sidetty import config
from sidetty.config import session


class ConfigRestoreSessionTest(unittest.TestCase):
    def test_restore_session_default_valid_and_invalid(self):
        with tempfile.TemporaryDirectory() as tmp:
            cfg_dir = Path(tmp)
            # Fichier absent : true par défaut.
            s = config.load_settings(cfg_dir)
            self.assertTrue(s["restore_session"])

            (cfg_dir / "config.toml").write_text("restore_session = false\n", encoding="utf-8")
            self.assertFalse(config.load_settings(cfg_dir)["restore_session"])

            (cfg_dir / "config.toml").write_text("restore_session = true\n", encoding="utf-8")
            self.assertTrue(config.load_settings(cfg_dir)["restore_session"])

            # Types invalides : repli sur true sans erreur.
            for bad in ('restore_session = "non"\n', "restore_session = 0\n"):
                (cfg_dir / "config.toml").write_text(bad, encoding="utf-8")
                self.assertTrue(config.load_settings(cfg_dir)["restore_session"])


class SessionLogicTest(unittest.TestCase):
    def test_round_trip_and_multilevel_rebuild(self):
        raw = {
            "active_tab": 1,
            "tabs": [
                {
                    "name": "  Serveur API  ",
                    "active_pane": 0,
                    "zoomed": False,
                    "root": {"kind": "pane", "cwd": "/tmp/app/api", "program": "claude"},
                },
                {
                    "name": "",
                    "active_pane": 2,
                    "zoomed": True,
                    "root": {
                        "kind": "split",
                        "orientation": "horizontal",
                        "ratio": 0.35,
                        "start": {"kind": "pane", "cwd": "/tmp/app", "program": None},
                        "end": {
                            "kind": "split",
                            "orientation": "vertical",
                            "ratio": 0.65,
                            "start": {"kind": "pane", "cwd": "/tmp/app/web", "program": "npm"},
                            "end": {"kind": "pane", "cwd": "/tmp/app/db", "program": None},
                        },
                    },
                },
            ],
        }
        with tempfile.TemporaryDirectory() as tmp:
            st = config.State(Path(tmp))
            st.set("sessions", {"/tmp/app": raw})
            st.save()

            reloaded = config.State(Path(tmp))
            norm = session.normalize_session(reloaded.get("sessions", {}).get("/tmp/app"))
            self.assertIsNotNone(norm)
            self.assertEqual(norm["active_tab"], 1)
            self.assertEqual(norm["tabs"][0]["name"], "Serveur API")
            self.assertIsNone(norm["tabs"][1]["name"])
            self.assertTrue(norm["tabs"][1]["zoomed"])
            self.assertEqual(norm["tabs"][1]["active_pane"], 2)

            # Reconstruction pure de l'arbre à plusieurs niveaux.
            spawned = []

            def make_leaf(cwd, program):
                spawned.append((cwd, program))
                return ("leaf", cwd, program)

            def make_split(orientation, ratio, start, end):
                return ("split", orientation, ratio, start, end)

            root, leaves = session.rebuild_tree(norm["tabs"][1]["root"], make_leaf, make_split)
            self.assertEqual(len(leaves), 3)
            self.assertEqual(
                spawned,
                [("/tmp/app", None), ("/tmp/app/web", "npm"), ("/tmp/app/db", None)],
            )
            self.assertEqual(root[0], "split")
            self.assertEqual(root[1], "horizontal")
            self.assertAlmostEqual(root[2], 0.35)
            self.assertEqual(root[4][1], "vertical")
            self.assertAlmostEqual(root[4][2], 0.65)

    def test_missing_empty_and_corrupted_sessions(self):
        self.assertIsNone(session.normalize_session(None))
        self.assertIsNone(session.normalize_session("corrompu"))
        self.assertIsNone(session.normalize_session({}))
        self.assertIsNone(session.normalize_session({"tabs": []}))
        self.assertIsNone(session.normalize_session({"tabs": [{"root": {"kind": "inconnu"}}]}))
        self.assertIsNone(session.normalize_session({"tabs": [{"root": {"kind": "split", "orientation": "diagonal"}}]}))

        # Un onglet valide survit à côté d'un onglet corrompu ; indices et proportions bornés.
        partial = {
            "active_tab": 99,
            "tabs": [
                {"root": "invalide"},
                {
                    "name": "OK",
                    "active_pane": -3,
                    "root": {
                        "kind": "split",
                        "orientation": "horizontal",
                        "ratio": 4.2,
                        "start": {"kind": "pane", "cwd": "/tmp"},
                        "end": {"kind": "pane", "cwd": "/tmp"},
                    },
                },
            ],
        }
        norm = session.normalize_session(partial)
        self.assertIsNotNone(norm)
        self.assertEqual(len(norm["tabs"]), 1)
        self.assertEqual(norm["active_tab"], 0)
        self.assertEqual(norm["tabs"][0]["active_pane"], 0)
        self.assertAlmostEqual(norm["tabs"][0]["root"]["ratio"], session.MAX_RATIO)

        # Ancien state.json sans clé sessions.
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "state.json").write_text(json.dumps({"projects": ["/tmp/demo"]}), encoding="utf-8")
            st = config.State(Path(tmp))
            self.assertIsNone(st.get("sessions"))

    def test_state_numeric_helpers_and_session_handle_inf_and_overflow(self):
        for bad in (float("inf"), float("-inf"), float("nan"), 10**400, True, "bad", None):
            self.assertEqual(config.safe_float(bad, 1.0, min_value=0.5, max_value=3.0), 1.0)
        for bad in (float("inf"), float("-inf"), float("nan"), True, "1e999", None):
            self.assertEqual(config.safe_int(bad, 340, min_value=250, max_value=16384), 340)
        self.assertEqual(config.safe_int(10**400, 340, min_value=250, max_value=16384), 16384)
        self.assertEqual(config.safe_int(100, 340, min_value=250, max_value=16384), 250)

        for bad_ratio in (float("inf"), float("-inf"), float("nan"), 10**400, True, "0.5"):
            raw = {
                "tabs": [
                    {
                        "root": {
                            "kind": "split",
                            "orientation": "horizontal",
                            "ratio": bad_ratio,
                            "start": {"kind": "pane", "cwd": "/tmp"},
                            "end": {"kind": "pane", "cwd": "/tmp"},
                        }
                    }
                ]
            }
            norm = session.normalize_session(raw)
            self.assertIsNotNone(norm)
            self.assertEqual(norm["tabs"][0]["root"]["ratio"], 0.5)

    def test_initial_command_and_resolve_cwd(self):
        self.assertEqual(session.initial_command_for_program("claude"), "claude --continue")
        self.assertIsNone(session.initial_command_for_program("vim"))
        self.assertIsNone(session.initial_command_for_program(None))

        with tempfile.TemporaryDirectory() as tmp:
            existing = Path(tmp) / "sub"
            existing.mkdir()
            missing = Path(tmp) / "disparu"
            self.assertEqual(session.resolve_cwd(str(existing), tmp), str(existing))
            self.assertEqual(session.resolve_cwd(str(missing), tmp), tmp)
            self.assertEqual(session.resolve_cwd("", tmp), tmp)

    def test_compute_resize_position(self):
        # Enfant de début (500/1000) : grandir +10 % → 600, rétrécir → 400.
        self.assertEqual(session.compute_resize_position(500, 1000, True, True, 80, 80), 600)
        self.assertEqual(session.compute_resize_position(500, 1000, True, False, 80, 80), 400)
        # Enfant de fin (500/1000) : grandir déplace la poignée vers le début → 400.
        self.assertEqual(session.compute_resize_position(500, 1000, False, True, 80, 80), 400)
        self.assertEqual(session.compute_resize_position(500, 1000, False, False, 80, 80), 600)
        # Bute sur les minima (80 px largeur, 60 px hauteur).
        self.assertEqual(session.compute_resize_position(120, 1000, True, False, 80, 80), 80)
        self.assertIsNone(session.compute_resize_position(80, 1000, True, False, 80, 80))
        self.assertEqual(session.compute_resize_position(500, 600, True, True, 60, 60), 540)
        self.assertIsNone(session.compute_resize_position(540, 600, True, True, 60, 60))
        # Division trop petite : rien.
        self.assertIsNone(session.compute_resize_position(80, 160, True, True, 80, 80))


if __name__ == "__main__":
    unittest.main()
