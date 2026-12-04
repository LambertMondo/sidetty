"""Tests de l'ouverture dans l'éditeur (mêmes cas partagés que tui/src/editor.rs, sans gi)."""

from pathlib import Path
import tomllib
import unittest

from sidetty import editor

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

    def test_in_path_finds_sh_and_rejects_missing(self):
        self.assertTrue(editor.in_path("sh"))
        self.assertFalse(editor.in_path("sidetty-programme-introuvable"))
        self.assertTrue(editor.in_path("/bin/sh"))
        self.assertFalse(editor.in_path("/nonexistent/hx"))


if __name__ == "__main__":
    unittest.main()
