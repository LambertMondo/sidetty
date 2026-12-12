"""Tests du menu d'un projet (mêmes cas partagés que tui/src/ui/project_menu.rs, sans gi)."""

from pathlib import Path
import tomllib
import unittest

from sidetty.ui.dialogs import project_menu

REPO_ROOT = Path(__file__).resolve().parents[2]
CASES_PATH = REPO_ROOT / "tests" / "fixtures" / "project_menu" / "cases.toml"


class ProjectMenuTest(unittest.TestCase):
    def test_shared_fixtures_entries(self):
        cases = tomllib.loads(CASES_PATH.read_text(encoding="utf-8"))["case"]
        self.assertGreaterEqual(len(cases), 3)
        for case in cases:
            with self.subTest(case=case["name"]):
                got = project_menu.entry_ids(case["git"], case["linked"])
                self.assertEqual(got, case["expected"])
                for entry in got:
                    if entry != project_menu.SEPARATOR:
                        self.assertIn(entry, project_menu.ENTRIES)

    def test_sections_split_on_separators(self):
        sections = project_menu.sections(True, True)
        self.assertEqual(len(sections), 3)
        self.assertEqual(sections[0][0], ("Nouveau terminal", "win.new-tab"))
        self.assertEqual(sections[1], [("Nouveau worktree…", "win.new-worktree"), ("Supprimer ce worktree…", "win.remove-worktree")])
        self.assertEqual(sections[2], [("Retirer de la liste", "win.remove-project")])


if __name__ == "__main__":
    unittest.main()
