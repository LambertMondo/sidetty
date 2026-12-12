"""Tests de la coloration de l'aperçu (mêmes couleurs que tui/src/text/highlight.rs, sans gi)."""

import unittest

from sidetty.text import highlight


@unittest.skipUnless(highlight.AVAILABLE, "Pygments absent")
class HighlightTest(unittest.TestCase):
    def _colour(self, text, path, word):
        spans = highlight.spans(text, path)
        i = text.index(word)
        return next((c for s, e, c in spans if s <= i < e), None)

    def test_rust_code_uses_the_same_palette_indices_as_the_terminal_flavour(self):
        text = '// commentaire\nfn main() {\n    let s = "texte";\n}\n'
        self.assertEqual(self._colour(text, "src/main.rs", "commentaire"), highlight.DIM)
        self.assertEqual(self._colour(text, "src/main.rs", "fn"), 5)
        self.assertEqual(self._colour(text, "src/main.rs", "texte"), 2)

    def test_languages_by_name_or_first_line_and_plain_text_refused(self):
        self.assertIsNotNone(highlight.spans('[package]\nname = "x"\n', "Cargo.toml"))
        self.assertIsNotNone(highlight.spans("all:\n\techo ok\n", "Makefile"))
        self.assertIsNotNone(highlight.spans("#!/bin/sh\necho ok\n", "outils/lancer"))
        self.assertIsNone(highlight.spans("juste du texte\n", "notes.txt"))
        self.assertIsNone(highlight.spans("sans extension\n", "LISEZMOI"))
        self.assertIsNone(highlight.spans("a" * (highlight.MAX_CHARS + 1), "gros.rs"))

    def test_spans_stay_inside_the_text_and_do_not_overlap(self):
        text = 'def f(x):\n    """doc"""\n    return x + 1  # fin\n'
        spans = highlight.spans(text, "a.py")
        last = 0
        for start, end, index in spans:
            self.assertLessEqual(last, start)
            self.assertLess(start, end)
            self.assertLessEqual(end, len(text))
            self.assertTrue(index in range(16) or index == highlight.DIM)
            last = end


if __name__ == "__main__":
    unittest.main()
