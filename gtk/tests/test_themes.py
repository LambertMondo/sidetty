"""Tests unitaires pour sidetty.themes (sans gi)."""

import unittest

from sidetty.config import themes


class ThemesTest(unittest.TestCase):
    def test_loads_all_shared_themes(self):
        loaded = themes.load()
        self.assertEqual(len(loaded), 9)
        for theme_id, theme in loaded.items():
            self.assertIn("name", theme, theme_id)
            self.assertIn("foreground", theme, theme_id)
            self.assertIn("background", theme, theme_id)
            self.assertEqual(len(theme["palette"]), 16, theme_id)
        self.assertTrue(themes.is_dark(loaded["adwaita-dark"]))
        self.assertFalse(themes.is_dark(loaded["adwaita-light"]))


if __name__ == "__main__":
    unittest.main()
