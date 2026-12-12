"""Tests de l'ouverture dans l'éditeur (mêmes cas partagés que tui/src/files/editor.rs, sans gi)."""

from pathlib import Path
import tomllib
import unittest

from sidetty.files import editor

REPO_ROOT = Path(__file__).resolve().parents[2]
CASES_PATH = REPO_ROOT / "tests" / "fixtures" / "editor" / "cases.toml"


def _load_cases(section: str):
    data = tomllib.loads(CASES_PATH.read_text(encoding="utf-8"))
    return data[section]


def _target(case: dict) -> editor.Target:
    return editor.Target(
        file=case["file"],
        line=case.get("line"),
        col=case.get("col"),
    )


class EditorFixturesTest(unittest.TestCase):
    def test_shared_fixtures_resolve(self):
        cases = _load_cases("resolve")
        self.assertGreaterEqual(len(cases), 5)
        for case in cases:
            with self.subTest(case=case["name"]):
                in_path_list = set(case.get("in_path", []))
                found = editor.resolve(
                    case.get("config"),
                    case.get("visual"),
                    case.get("env_editor"),
                    lambda p, avail=in_path_list: p in avail,
                )
                self.assertEqual(found, case.get("expected"))

    def test_shared_fixtures_argv_and_shell_line(self):
        cases = _load_cases("argv")
        self.assertGreaterEqual(len(cases), 10)
        for case in cases:
            with self.subTest(case=case["name"]):
                argv = editor.build_argv(case["editor"], _target(case))
                self.assertEqual(argv, case["argv"])
                self.assertEqual(editor.shell_line(argv), case["shell"])

    def test_shared_fixtures_reuse(self):
        cases = _load_cases("reuse")
        self.assertGreaterEqual(len(cases), 8)
        for case in cases:
            with self.subTest(case=case["name"]):
                ed = case["editor"]
                self.assertEqual(editor.reuse_command(ed, _target(case)), case.get("expected"))
                self.assertEqual(list(editor.process_names(ed)), case["names"])

    def test_shared_fixtures_passthrough(self):
        cases = _load_cases("passthrough")
        self.assertGreaterEqual(len(cases), 3)
        for case in cases:
            fg = case.get("foreground")
            with self.subTest(foreground=fg):
                self.assertEqual(editor.passthrough_keys(fg), case["keys"])

    def test_shared_fixtures_first_hunk_line(self):
        cases = _load_cases("hunk")
        self.assertGreaterEqual(len(cases), 4)
        for case in cases:
            with self.subTest(case=case["name"]):
                self.assertEqual(editor.first_hunk_line(case["diff"]), case.get("line"))

    def test_shared_fixtures_distro(self):
        cases = _load_cases("distro")
        self.assertGreaterEqual(len(cases), 8)
        for case in cases:
            with self.subTest(case=case["name"]):
                self.assertEqual(editor.distro_from_os_release(case["text"]), case.get("expected"))

    def test_shared_fixtures_install(self):
        cases = _load_cases("install")
        self.assertGreaterEqual(len(cases), 5)
        for case in cases:
            with self.subTest(case=case["name"]):
                self.assertEqual(editor.helix_install_hint(case.get("distro")), case.get("command"))

    def test_shared_fixtures_helix_download(self):
        for case in _load_cases("helix_asset"):
            with self.subTest(case=case["name"]):
                got = editor.helix_asset(case["arch"])
                if "asset" in case:
                    self.assertEqual(got, (case["asset"], case["sha256"], case["size"]))
                    self.assertEqual(editor.helix_url(got[0]), case["url"])
                else:
                    self.assertIsNone(got)
        for case in _load_cases("helix_dir"):
            with self.subTest(case=case["name"]):
                self.assertEqual(editor.managed_helix_dir(case.get("data_home"), case["home"]), case["expected"])
        for case in _load_cases("managed"):
            with self.subTest(case=case["name"]):
                in_path = set(case["in_path"])
                got = editor.with_managed_helix(case.get("resolved"), case.get("managed"), lambda p: p in in_path)
                self.assertEqual(got, case.get("expected"))

    def test_shared_fixtures_helix_theme(self):
        cases = _load_cases("helix_theme")
        self.assertGreaterEqual(len(cases), 4)
        for case in cases:
            with self.subTest(case=case["name"]):
                got = editor.with_helix_theme(case["argv"], case.get("managed"), case.get("user_config", False))
                self.assertEqual(got, case["expected"])
        for case in _load_cases("helix_user_config"):
            with self.subTest(case=case["name"]):
                self.assertEqual(editor.user_helix_config(case.get("config_home"), case["home"]), case["expected"])
        files = tomllib.loads(CASES_PATH.read_text(encoding="utf-8"))["helix_files"]
        self.assertEqual(editor.HELIX_CONFIG, files["config"])
        theme = editor.helix_theme()
        self.assertIsNotNone(theme)
        self.assertGreater(len(tomllib.loads(theme)), 40)

    def test_shared_fixtures_nano_defaults(self):
        cases = _load_cases("nano_defaults")
        self.assertGreaterEqual(len(cases), 4)
        for case in cases:
            with self.subTest(case=case["name"]):
                got = editor.with_nano_defaults(case["argv"], case.get("user_config", False))
                self.assertEqual(got, case["expected"])
        for case in _load_cases("nano_user_configs"):
            with self.subTest(case=case["name"]):
                self.assertEqual(editor.user_nano_configs(case.get("config_home"), case["home"]), case["expected"])
        for case in _load_cases("resolve_managed"):
            with self.subTest(case=case["name"]):
                in_path_list = set(case.get("in_path", []))
                got = editor.resolve_with_managed(
                    case.get("config"),
                    case.get("visual"),
                    case.get("env_editor"),
                    case.get("managed"),
                    lambda p, avail=in_path_list: p in avail,
                )
                self.assertEqual(got, case.get("expected"))
        for case in _load_cases("nano_multibuffer"):
            with self.subTest(case=case["name"]):
                self.assertEqual(editor.with_nano_multibuffer(case["argv"], case["reuse"]), case["expected"])
        for case in _load_cases("reuse_nano"):
            with self.subTest(case=case["name"]):
                got = editor.nano_reuse_steps(case["editor"], _target(case), same_file=case["same_file"])
                expected = [s.encode("utf-8") for s in case["steps"]] if "steps" in case else None
                self.assertEqual(got, expected)
        for case in _load_cases("nano_title"):
            with self.subTest(case=case["name"]):
                self.assertEqual(editor.nano_title_shows(case["title"], case["file"]), case["expected"])
        self.assertEqual(editor.process_names(["nano"]), ("nano",))

    def test_command_hint(self):
        self.assertIn("Ctrl+S", editor.command_hint("nano"))
        self.assertIn("Ctrl+S", editor.command_hint("/usr/bin/nano -l"))
        self.assertIn(":wq", editor.command_hint("hx"))
        self.assertIn(":wq", editor.command_hint("/opt/helix"))
        self.assertIn(":wq", editor.command_hint("nvim"))
        self.assertIn("Ctrl+Q", editor.command_hint("micro"))
        self.assertIn("Ctrl+X", editor.command_hint("emacs"))
        self.assertIn(":wq", editor.command_hint("kak"))
        self.assertIsNone(editor.command_hint("joe"))
        self.assertIsNone(editor.command_hint(None))

    def test_in_path_finds_sh_and_rejects_missing(self):
        self.assertTrue(editor.in_path("sh"))
        self.assertFalse(editor.in_path("sidetty-programme-introuvable"))
        self.assertTrue(editor.in_path("/bin/sh"))
        self.assertFalse(editor.in_path("/nonexistent/hx"))


if __name__ == "__main__":
    unittest.main()
