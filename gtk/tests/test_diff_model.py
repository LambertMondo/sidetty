"""Tests du modèle de diff (mêmes cas partagés que tui/src/git/diff.rs, sans gi)."""

from pathlib import Path
import tomllib
import unittest

from sidetty.git import diff as diff_model

REPO_ROOT = Path(__file__).resolve().parents[2]
CASES = tomllib.loads((REPO_ROOT / "tests" / "fixtures" / "diff" / "cases.toml").read_text(encoding="utf-8"))


def _pairs(v):
    return None if v is None else [tuple(p) for p in v]


class DiffModelTest(unittest.TestCase):
    def test_shared_fixtures_parse(self):
        self.assertGreaterEqual(len(CASES["parse"]), 4)
        for case in CASES["parse"]:
            with self.subTest(case=case["name"]):
                model = diff_model.parse(case["text"])
                got = [[r.kind, r.old or 0, r.new or 0, r.text] for r in model.rows]
                expected = [[k, o, n, t] for k, o, n, t in case["rows"]]
                self.assertEqual(got, expected)
                self.assertEqual(model.files, case["files"])
                for row, ranges in case.get("emphasis", []):
                    self.assertEqual(model.emphasis[row], _pairs(ranges))

    def test_shared_fixtures_intraline(self):
        for case in CASES["intraline"]:
            with self.subTest(case=case["name"]):
                got = diff_model.intraline(case["a"], case["b"])
                expected = None if "old" not in case else (_pairs(case["old"]), _pairs(case["new"]))
                self.assertEqual(got, expected)

    def test_shared_fixtures_split(self):
        for case in CASES["split"]:
            with self.subTest(case=case["name"]):
                model = diff_model.parse(case["text"])
                split = diff_model.split_rows(model.rows)
                expected = [
                    ("full", r[1]) if r[0] == "full" else ("pair", None if r[1] < 0 else r[1], None if r[2] < 0 else r[2])
                    for r in case["rows"]
                ]
                self.assertEqual(split, expected)
                self.assertEqual(diff_model.change_starts(model.rows), case["starts"])
                self.assertEqual(diff_model.split_change_starts(model.rows, split), case["split_starts"])

    DIFF = (
        "diff --git a/src/a.py b/src/a.py\n--- a/src/a.py\n+++ b/src/a.py\n@@ -1,3 +1,3 @@\n"
        " def f():\n-    return 1  # un\n+    return 2  # un\n x = 0\n"
    )

    def test_render_unified_numbers_signs_emphasis_and_blocks(self):
        model = diff_model.parse(self.DIFF)
        text, ranges, starts = diff_model.render_unified(model)
        lines = text.split("\n")
        self.assertEqual(lines[5], "    2       -    return 1  # un")
        self.assertEqual(lines[6], "          2 +    return 2  # un")
        self.assertEqual(starts, [5])
        start6 = len("\n".join(lines[:6])) + 1
        em = [(s - start6, e - start6) for s, e, t in ranges if t == "add-em"]
        self.assertEqual(em, [(24, 25)], "le « 2 » ajouté est surligné")
        self.assertIn((start6, start6 + len(lines[6]) + 1, "add"), ranges)

    def test_render_split_keeps_both_sides_aligned(self):
        model = diff_model.parse(self.DIFF)
        left, _, right, right_ranges, starts = diff_model.render_split(model, diff_model.split_rows(model.rows))
        self.assertEqual(left.count("\n"), right.count("\n"))
        self.assertEqual(left.split("\n")[5], "    2 -    return 1  # un")
        self.assertEqual(right.split("\n")[5], "    2 +    return 2  # un")
        self.assertEqual(right.split("\n")[0], " ", "en-tête de fichier : ligne blanche à droite")
        self.assertIn("file", [t for _, _, t in right_ranges])
        self.assertEqual(starts, [5])

    def test_syntax_spans_follow_each_side(self):
        from sidetty.text import highlight

        if not highlight.AVAILABLE:
            self.skipTest("Pygments absent")
        model = diff_model.parse(self.DIFF)
        syntax = diff_model.syntax_spans(model, highlight.spans)
        row = model.rows[5]
        kinds = {row.text[s:e]: c for s, e, c in syntax[5]}
        self.assertEqual(kinds.get("return"), 5)
        self.assertEqual(kinds.get("# un"), highlight.DIM)
        self.assertIsNone(syntax[0], "en-tête de fichier : pas de coloration")

    def test_syntax_spans_new_script_with_shebang(self):
        from sidetty.text import highlight

        if not highlight.AVAILABLE:
            self.skipTest("Pygments absent")
        diff = (
            "diff --git a/bin/run b/bin/run\nnew file mode 100755\n--- /dev/null\n+++ b/bin/run\n"
            "@@ -0,0 +1,2 @@\n+#!/bin/sh\n+echo ok\n"
        )
        model = diff_model.parse(diff)
        syntax = diff_model.syntax_spans(model, highlight.spans)
        self.assertIsNotNone(syntax[5], "nouveau script sans extension avec #! doit être coloré")
        self.assertIsNotNone(syntax[6])

    def test_jump_target_keeps_context_above(self):
        self.assertEqual(diff_model.jump_target([10, 40], 0, True), 7)
        self.assertEqual(diff_model.jump_target([10, 40], 7, True), 37)
        self.assertIsNone(diff_model.jump_target([10, 40], 37, True))
        self.assertEqual(diff_model.jump_target([10, 40], 37, False), 7)
        self.assertIsNone(diff_model.jump_target([10, 40], 7, False))

    def test_long_diff_is_truncated(self):
        text = "\n".join(["@@ -1 +1 @@"] + [" x"] * (diff_model.MAX_LINES + 5))
        model = diff_model.parse(text)
        self.assertEqual(len(model.rows), diff_model.MAX_LINES)
        self.assertEqual(model.truncated, 6)

    def test_large_line_numbers_widen_gutter(self):
        diff = "@@ -100000,2 +100000,2 @@\n-old\n+new\n ctx\n"
        model = diff_model.parse(diff)
        uni, _, _ = diff_model.render_unified(model)
        uni_lines = uni.split("\n")
        self.assertEqual(uni_lines[1], "100000        -old")
        self.assertEqual(uni_lines[2], "       100000 +new")
        self.assertEqual(uni_lines[3], "100001 100001  ctx")
        left, _, right, _, _ = diff_model.render_split(model, diff_model.split_rows(model.rows))
        self.assertEqual(left.split("\n")[1], "100000 -old")
        self.assertEqual(right.split("\n")[1], "100000 +new")


if __name__ == "__main__":
    unittest.main()
