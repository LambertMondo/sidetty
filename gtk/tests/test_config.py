"""Tests de lecture et normalisation des réglages dans config.toml (sans gi)."""

from contextlib import redirect_stderr
import io
from pathlib import Path
import tempfile
import unittest

from sidetty import config, i18n


class EditorConfigTest(unittest.TestCase):
    def setUp(self):
        self._saved_lang = i18n._lang
        i18n.init("fr")

    def tearDown(self):
        i18n._lang = self._saved_lang

    def _load(self, toml_text: str | None):
        with tempfile.TemporaryDirectory() as tmp:
            cfg_dir = Path(tmp)
            if toml_text is not None:
                (cfg_dir / "config.toml").write_text(toml_text, encoding="utf-8")
            err = io.StringIO()
            with redirect_stderr(err):
                settings = config.load_settings(cfg_dir)
            return settings, err.getvalue()

    def test_defaults(self):
        settings, stderr = self._load(None)
        self.assertEqual(stderr, "")
        self.assertIsNone(settings["editor"])
        self.assertEqual(settings["editor_placement"], "split")
        self.assertTrue(settings["editor_reuse"])
        self.assertEqual(settings["path_links"], "preview")
        self.assertEqual(settings["commands"], [])

    def test_notification_modes(self):
        for value in ("active", " ALL ", "off"):
            settings, err = self._load(f'notifications = "{value}"')
            self.assertEqual(settings["notifications"], value.strip().lower())
            self.assertFalse(err)
        settings, err = self._load("notifications = false")
        self.assertEqual(settings["notifications"], "active")
        self.assertIn("notifications", err)

    def test_valid_values(self):
        settings, stderr = self._load(
            'editor = "hx --vsplit"\n'
            'editor_placement = "Tab"\n'
            "editor_reuse = false\n"
            'path_links = "editor"\n'
        )
        self.assertEqual(stderr, "")
        self.assertEqual(settings["editor"], ["hx", "--vsplit"])
        self.assertEqual(settings["editor_placement"], "tab")
        self.assertFalse(settings["editor_reuse"])
        self.assertEqual(settings["path_links"], "editor")

        settings, stderr = self._load('editor = ["hx", "{file}:{line}"]\n')
        self.assertEqual(stderr, "")
        self.assertEqual(settings["editor"], ["hx", "{file}:{line}"])

    def test_empty_values_use_defaults_without_warning(self):
        settings, stderr = self._load('editor = ""\neditor_reuse = "oui"\n')
        self.assertEqual(stderr, "")
        self.assertIsNone(settings["editor"])
        self.assertTrue(settings["editor_reuse"])

        settings, stderr = self._load('editor = ["  "]\n')
        self.assertEqual(stderr, "")
        self.assertIsNone(settings["editor"])

    def test_invalid_values_warn_and_fallback(self):
        settings, stderr = self._load(
            "editor = 3\n"
            'editor_placement = "bas"\n'
            "path_links = 1\n"
            "scrollback = 42\n"
        )
        self.assertIsNone(settings["editor"])
        self.assertEqual(settings["editor_placement"], "split")
        self.assertTrue(settings["editor_reuse"])
        self.assertEqual(settings["path_links"], "preview")
        self.assertEqual(settings["commands"], [])
        self.assertEqual(settings["scrollback"], 42)
        self.assertIn("editor invalide", stderr)
        self.assertIn("bas", stderr)
        self.assertIn("path_links", stderr)

        settings, stderr = self._load('editor = "hx \'non fermé"\n')
        self.assertIsNone(settings["editor"])
        self.assertIn("editor ignoré", stderr)

        settings, stderr = self._load('editor = ["hx", 123]\n')
        self.assertIsNone(settings["editor"])
        self.assertIn("editor invalide", stderr)

    def test_commands_valid(self):
        settings, stderr = self._load(
            '[[commands]]\n'
            'name = "Docker"\n'
            'run = "lazydocker"\n'
            '\n'
            '[[commands]]\n'
            'name = "  Tests en continu  "\n'
            'run = "bacon test | head -n 20"\n'
            'placement = "Split"\n'
            '\n'
            '[[commands]]\n'
            'name = "Logs"\n'
            'run = "tail -f app.log && echo ok"\n'
            'placement = "tab"\n'
        )
        self.assertEqual(stderr, "")
        self.assertEqual(
            settings["commands"],
            [
                {"name": "Docker", "run": "lazydocker", "placement": "tab"},
                {"name": "Tests en continu", "run": "bacon test | head -n 20", "placement": "split"},
                {"name": "Logs", "run": "tail -f app.log && echo ok", "placement": "tab"},
            ],
        )

    def test_commands_invalid_entries_and_unknown_placement(self):
        settings, stderr = self._load(
            '[[commands]]\n'
            'run = "missing-name"\n'
            '\n'
            '[[commands]]\n'
            'name = "Sans run"\n'
            '\n'
            '[[commands]]\n'
            'name = 123\n'
            'run = "bad-name-type"\n'
            '\n'
            '[[commands]]\n'
            'name = "Run vide"\n'
            'run = "   "\n'
            '\n'
            '[[commands]]\n'
            'name = "Placement inconnu"\n'
            'run = "htop"\n'
            'placement = "bas"\n'
            '\n'
            '[[commands]]\n'
            'name = "Valide"\n'
            'run = "echo ok"\n'
        )
        self.assertEqual(
            settings["commands"],
            [
                {"name": "Placement inconnu", "run": "htop", "placement": "tab"},
                {"name": "Valide", "run": "echo ok", "placement": "tab"},
            ],
        )
        self.assertIn("commande n° 1 ignorée", stderr)
        self.assertIn("commande n° 2 ignorée", stderr)
        self.assertIn("commande n° 3 ignorée", stderr)
        self.assertIn("commande n° 4 ignorée", stderr)
        self.assertIn("commande n° 5", stderr)
        self.assertIn("bas", stderr)

        settings, stderr = self._load('commands = ["echo"]\n')
        self.assertEqual(settings["commands"], [])
        self.assertIn("commande n° 1 ignorée", stderr)

        settings, stderr = self._load('commands = "echo"\n')
        self.assertEqual(settings["commands"], [])
        self.assertIn("commands", stderr)

    def test_update_and_nested_launch(self):
        settings, stderr = self._load(None)
        self.assertTrue(settings["check_updates"])
        self.assertEqual(settings["nested_launch"], "ask")
        settings, stderr = self._load('check_updates = false\nnested_launch = "Window"\n')
        self.assertEqual(stderr, "")
        self.assertFalse(settings["check_updates"])
        self.assertEqual(settings["nested_launch"], "window")
        settings, stderr = self._load('check_updates = "non"\nnested_launch = "toujours"\n')
        self.assertTrue(settings["check_updates"])
        self.assertEqual(settings["nested_launch"], "ask")
        self.assertIn("toujours", stderr)

    def test_worktree_prefill(self):
        settings, stderr = self._load(None)
        self.assertEqual(stderr, "")
        self.assertIsNone(settings["worktree_prefill"])

        settings, stderr = self._load('worktree_prefill = "  claude  "\n')
        self.assertEqual(stderr, "")
        self.assertEqual(settings["worktree_prefill"], "claude")

        settings, stderr = self._load('worktree_prefill = "   "\n')
        self.assertEqual(stderr, "")
        self.assertIsNone(settings["worktree_prefill"])

        settings, stderr = self._load("worktree_prefill = 123\n")
        self.assertIsNone(settings["worktree_prefill"])
        self.assertIn("worktree_prefill", stderr)

    def test_invalid_numeric_settings_and_non_object_state(self):
        settings, _stderr = self._load('scrollback = "beaucoup"\npoll_interval = 0\n')
        self.assertEqual(settings["scrollback"], 10000)
        self.assertEqual(settings["poll_interval"], 3)

        settings2, _stderr2 = self._load("scrollback = true\npoll_interval = -2\n")
        self.assertEqual(settings2["scrollback"], 10000)
        self.assertEqual(settings2["poll_interval"], 1)

        settings3, _stderr3 = self._load("poll_interval = 5000000000\n")
        self.assertEqual(settings3["poll_interval"], config.MAX_POLL_INTERVAL)

        with tempfile.TemporaryDirectory() as tmp:
            state_path = Path(tmp) / "state.json"
            state_path.write_text("null\n", encoding="utf-8")
            st = config.State(config_dir=tmp)
            self.assertEqual(st.data, {})
            st.set("theme", "nord")
            st.save()
            self.assertEqual(config.State(config_dir=tmp).get("theme"), "nord")


if __name__ == "__main__":
    unittest.main()
