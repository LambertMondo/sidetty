"""Onglet Markdown : fichiers retenus et groupés par dossier (mêmes cas partagés que
tui/src/files/mod.rs, sans gi)."""

from pathlib import Path
import tomllib
import unittest

from sidetty import files

REPO_ROOT = Path(__file__).resolve().parents[2]
CASES = tomllib.loads((REPO_ROOT / "tests" / "fixtures" / "md_groups" / "cases.toml").read_text(encoding="utf-8"))


def _md(rel):
    directory, _, name = rel.rpartition("/")
    return files.MdFile(rel_path=rel, name=name, directory=directory, mtime=0, mtime_ns=0)


class MarkdownGroupsTest(unittest.TestCase):
    def test_shared_fixtures(self):
        self.assertGreaterEqual(len(CASES["case"]), 4)
        for case in CASES["case"]:
            with self.subTest(case=case["name"]):
                items = [_md(f) for f in case["files"]]
                got = []
                for row in files.md_rows(items, set(case["expanded"])):
                    if row[0] == "dir":
                        got.append(["dir", row[1], len(row[2]), row[3]])
                    else:
                        got.append(["file", items[row[1]].rel_path])
                self.assertEqual(got, case["rows"])

    def test_shared_listed_paths(self):
        listed = CASES["listed"]
        self.assertTrue(listed["yes"] and listed["no"])
        for rel in listed["yes"]:
            self.assertTrue(files.in_markdown_tab(rel), rel)
        for rel in listed["no"]:
            self.assertFalse(files.in_markdown_tab(rel), rel)

    def test_row_keys(self):
        items = [_md("docs/a.md")]
        rows = files.md_rows(items, set())
        self.assertEqual([files.md_row_key(r, items) for r in rows], ["docs/", "docs/a.md"])


if __name__ == "__main__":
    unittest.main()
