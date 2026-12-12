"""Le logo pixelisé de l'application de bureau reprend le dessin de la version terminal."""

from pathlib import Path
import ast
import re
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]


def _python_logo():
    """`BIG` et `BIG_SPLIT` de gtk/sidetty/ui/logo.py, lus sans importer GTK."""
    tree = ast.parse((REPO_ROOT / "gtk" / "sidetty" / "ui" / "logo.py").read_text(encoding="utf-8"))
    found = {}
    for node in tree.body:
        if isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name) and node.targets[0].id in ("BIG", "BIG_SPLIT"):
            found[node.targets[0].id] = ast.literal_eval(node.value)
    return found["BIG"], found["BIG_SPLIT"]


class LogoTest(unittest.TestCase):
    def test_same_drawing_as_the_terminal_flavour(self):
        rust = (REPO_ROOT / "tui" / "src" / "ui" / "logo.rs").read_text(encoding="utf-8")
        block = re.search(r"const BIG: \[&str; \d+\] = \[(.*?)\];", rust, re.S).group(1)
        rust_rows = tuple(re.findall(r'"([^"]*)"', block))
        rust_split = int(re.search(r"const BIG_SPLIT: usize = (\d+);", rust).group(1))
        rows, split = _python_logo()
        self.assertEqual(rows, rust_rows)
        self.assertEqual(split, rust_split)
        self.assertTrue(all(len(r) == len(rows[0]) for r in rows))


if __name__ == "__main__":
    unittest.main()
