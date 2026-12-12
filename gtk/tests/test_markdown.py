"""Tests de l'analyseur Markdown Python contre les fixtures partagées (sans gi)."""

import json
import unittest
from pathlib import Path

from sidetty.text import markdown

FIXTURES_DIR = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "markdown"


class MarkdownFixturesTest(unittest.TestCase):
    def test_all_shared_fixtures(self):
        cases = sorted(FIXTURES_DIR.glob("*.md"))
        self.assertGreaterEqual(len(cases), 14, "au moins 14 fixtures attendues")
        for md_path in cases:
            json_path = md_path.with_suffix(".json")
            with self.subTest(case=md_path.name):
                self.assertTrue(json_path.is_file(), f"JSON attendu manquant : {json_path}")
                actual = markdown.parse(md_path.read_text(encoding="utf-8"))
                expected = json.loads(json_path.read_text(encoding="utf-8"))
                self.assertEqual(actual, expected)

    def test_empty_and_entities_without_semicolon(self):
        self.assertEqual(markdown.parse(""), [])
        blocks = markdown.parse("Reste brut : &copy et &amp sans point-virgule, mais &amp; et &#x41; décodés.")
        self.assertEqual(
            blocks,
            [
                {
                    "type": "paragraph",
                    "inlines": [{"text": "Reste brut : &copy et &amp sans point-virgule, mais & et A décodés."}],
                }
            ],
        )

    def test_surrogate_numeric_entities_replaced_with_fffd(self):
        blocks = markdown.parse("&#55296; &#57343; &#xD800; &#xDFFF; &#x1F600;")
        text = blocks[0]["inlines"][0]["text"]
        self.assertEqual(text, "\ufffd \ufffd \ufffd \ufffd 😀")
        text.encode("utf-8")  # ne doit pas lever UnicodeEncodeError

    def test_emphasis_after_unmatched_closer_and_popped_delimiters(self):
        self.assertEqual(
            markdown.parse("**a *b c_ d* e** _f_"),
            [
                {
                    "type": "paragraph",
                    "inlines": [
                        {"text": "a ", "bold": True},
                        {"text": "b c_ d", "bold": True, "italic": True},
                        {"text": " e", "bold": True},
                        {"text": " "},
                        {"text": "f", "italic": True},
                    ],
                }
            ],
        )
        self.assertEqual(
            markdown.parse("**a *b c~ d* e** ~f~"),
            [
                {
                    "type": "paragraph",
                    "inlines": [
                        {"text": "a ", "bold": True},
                        {"text": "b c~ d", "bold": True, "italic": True},
                        {"text": " e", "bold": True},
                        {"text": " "},
                        {"text": "f", "strike": True},
                    ],
                }
            ],
        )
        self.assertEqual(
            markdown.parse("a**b c*d*e"),
            [
                {
                    "type": "paragraph",
                    "inlines": [
                        {"text": "a**b c"},
                        {"text": "d", "italic": True},
                        {"text": "e"},
                    ],
                }
            ],
        )


class TableLayoutTest(unittest.TestCase):
    """Coupe des tableaux à la largeur visible (même règle que la version terminal)."""

    def test_column_widths_shrink_widest_first(self):
        self.assertEqual(markdown.table_column_widths([22, 16, 9], None), [22, 16, 9])
        self.assertEqual(markdown.table_column_widths([22, 16, 9], 80), [22, 16, 9])
        widths = markdown.table_column_widths([22, 16, 9], 32)
        self.assertLessEqual(sum(widths) + 3 * 2, 32)
        self.assertEqual(widths[2], 9, "une colonne courte garde sa largeur")
        # Trop étroit : chaque colonne garde au moins 3 colonnes.
        self.assertEqual(markdown.table_column_widths([22, 16, 9], 6), [3, 3, 3])

    def test_wrap_segments_breaks_between_words_without_losing_text(self):
        segs = [("valeur très longue ", []), ("ici", ["bold"])]
        lines = markdown.wrap_segments(segs, 10)
        texts = ["".join(t for t, _ in line) for line in lines]
        self.assertEqual(texts, ["valeur", "très", "longue ici"])
        self.assertIn(("ici", ["bold"]), lines[2])
        for text in texts:
            self.assertLessEqual(markdown.display_width(text), 10)

    def test_wrap_segments_hard_breaks_long_words_and_keeps_empty_cells(self):
        lines = markdown.wrap_segments([("tui/src/window/render.rs", ["inline-code"])], 10)
        self.assertEqual(["".join(t for t, _ in line) for line in lines], ["tui/src/wi", "ndow/rende", "r.rs"])
        self.assertEqual(markdown.wrap_segments([], 5), [[]])
        self.assertEqual(markdown.wrap_segments([("日本語", [])], 4), [[("日本", [])], [("語", [])]])


if __name__ == "__main__":
    unittest.main()
