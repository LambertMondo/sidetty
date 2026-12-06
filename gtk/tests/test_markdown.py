"""Tests de l'analyseur Markdown Python contre les fixtures partagées (sans gi)."""

import json
import unittest
from pathlib import Path

from sidetty import markdown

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


if __name__ == "__main__":
    unittest.main()
