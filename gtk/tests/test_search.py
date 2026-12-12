"""Tests de recherche dans le contenu (cas partagés avec tui/src/files/search.rs, sans gi)."""

import json
from pathlib import Path
import subprocess
import tempfile
import threading
import unittest

from sidetty.files import search

REPO_ROOT = Path(__file__).resolve().parents[2]
FIXTURES_DIR = REPO_ROOT / "tests" / "fixtures" / "search"


def _load_expected(name: str) -> list[search.Match]:
    items = json.loads((FIXTURES_DIR / name).read_text(encoding="utf-8"))
    return [
        search.Match(
            path=m["path"],
            line=m["line"],
            col=m["col"],
            text=m["text"],
            ranges=[tuple(r) for r in m["ranges"]],
        )
        for m in items
    ]


class SearchTest(unittest.TestCase):
    def test_engine_and_argv(self):
        self.assertEqual(search.engine(True, True), search.Engine.RG)
        self.assertEqual(search.engine(True, False), search.Engine.RG)
        self.assertEqual(search.engine(False, True), search.Engine.GIT_GREP)
        self.assertIsNone(search.engine(False, False))

        self.assertEqual(
            search.build_argv(search.Engine.RG, "foo", regex=False),
            [
                "rg", "--json", "--line-number", "--column", "--smart-case",
                "--max-columns", "300", "--max-columns-preview", "--fixed-strings", "-e", "foo",
            ],
        )
        self.assertEqual(
            search.build_argv(search.Engine.RG, "foo.*bar", regex=True),
            [
                "rg", "--json", "--line-number", "--column", "--smart-case",
                "--max-columns", "300", "--max-columns-preview", "-e", "foo.*bar",
            ],
        )
        self.assertEqual(
            search.build_argv(search.Engine.GIT_GREP, "foo", regex=False),
            ["git", "grep", "-n", "--column", "-I", "--untracked", "--exclude-standard", "-F", "-e", "foo"],
        )
        self.assertEqual(
            search.build_argv(search.Engine.GIT_GREP, "foo.*bar", regex=True),
            ["git", "grep", "-n", "--column", "-I", "--untracked", "--exclude-standard", "-e", "foo.*bar"],
        )

    def test_shared_search_fixtures(self):
        rg_raw = (FIXTURES_DIR / "rg-real.jsonl").read_text(encoding="utf-8")
        self.assertEqual(search.parse_rg_json(rg_raw), _load_expected("rg-real.expected.json"))

        gg_raw = (FIXTURES_DIR / "git-grep-real.txt").read_text(encoding="utf-8")
        self.assertEqual(search.parse_git_grep(gg_raw), _load_expected("git-grep-real.expected.json"))

    def test_ignores_unreadable_lines(self):
        bad_rg = (
            "not json\n"
            '{"type":"match","data":{"path":{"bytes":"YQ=="},"lines":{"text":"x"},"line_number":1}}\n'
            '{"type":"begin"}\n'
        )
        self.assertEqual(search.parse_rg_json(bad_rg), [])

        bad_gg = "no colons\nfoo:bar:baz:text\n:1:1:empty path\nfoo:0:1:zero line\nfoo:1:0:zero col\n"
        self.assertEqual(search.parse_git_grep(bad_gg), [])

    def test_run_search_git_grep_and_rg_in_temp_repo(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q"], cwd=root, check=True, capture_output=True)
            (root / "sub dir").mkdir()
            (root / "sub dir" / "note:1.txt").write_text("été: café et café\n", encoding="utf-8")
            (root / "many.txt").write_text("".join(f"ligne {i} café\n" for i in range(30)), encoding="utf-8")

            engines = [search.Engine.GIT_GREP]
            if search.rg_available():
                engines.append(search.Engine.RG)

            for eng in engines:
                with self.subTest(engine=eng):
                    res = search.run_search(root, eng, "café", regex=False)
                    self.assertIsNone(res.error)
                    self.assertFalse(res.truncated)
                    self.assertFalse(res.cancelled)
                    self.assertFalse(res.timed_out)
                    self.assertEqual(len(res.matches), 31)
                    note = next(m for m in res.matches if m.path == "sub dir/note:1.txt")
                    self.assertEqual((note.line, note.col), (1, 6))
                    if eng == search.Engine.RG:
                        self.assertEqual(note.ranges, [(5, 9), (13, 17)])

                    # Troncature.
                    res_trunc = search.run_search(root, eng, "café", regex=False, max_matches=5)
                    self.assertTrue(res_trunc.truncated)
                    self.assertEqual(len(res_trunc.matches), 5)
                    self.assertIsNone(res_trunc.error)

                    # Aucune correspondance : pas une erreur.
                    res_empty = search.run_search(root, eng, "introuvable_xyz_987", regex=False)
                    self.assertEqual(res_empty.matches, [])
                    self.assertIsNone(res_empty.error)

                    # Regex invalide : erreur remontée.
                    res_err = search.run_search(root, eng, "[invalide", regex=True)
                    self.assertIsNotNone(res_err.error)

                    # Annulation préalable.
                    cancel = threading.Event()
                    cancel.set()
                    res_cancel = search.run_search(root, eng, "café", regex=False, cancel=cancel)
                    self.assertTrue(res_cancel.cancelled)
                    self.assertEqual(res_cancel.matches, [])

    def test_display_snippet_and_markup(self):
        m_rg = search.Match(path="a.rs", line=1, col=5, text="  \tété café", ranges=[(3, 6), (7, 11)])
        self.assertEqual(search.display_snippet(m_rg, "café", regex=False), ("été café", [(0, 3), (4, 8)]))

        m_gg = search.Match(path="a.rs", line=1, col=7, text="  été café", ranges=[])
        self.assertEqual(search.display_snippet(m_gg, "café", regex=False), ("été café", [(4, 8)]))
        self.assertEqual(search.display_snippet(m_gg, "café", regex=True), ("été café", []))

        # Casse intelligente (`git grep -i` sur un motif tout en minuscules).
        m_ci = search.Match(path="a.rs", line=1, col=7, text="  été Café", ranges=[])
        self.assertEqual(search.display_snippet(m_ci, "café", regex=False), ("été Café", [(4, 8)]))
        self.assertEqual(search.display_snippet(m_ci, "CAFÉ", regex=False), ("été Café", []))

        markup = search.markup_snippet("a < b & c", [(2, 7)])
        self.assertIn("&lt; b &amp;", markup)
        self.assertIn("<span ", markup)
        self.assertEqual(search.markup_snippet("x < y", []), "x &lt; y")


if __name__ == "__main__":
    unittest.main()
