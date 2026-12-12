"""Tests unitaires du rail latéral, du repli des cartes et de leur persistance (sans gi)."""

import json
import tempfile
import unittest
from pathlib import Path

from sidetty.ui.sidebar import sidebar_logic as sl


class RailLogicTest(unittest.TestCase):
    def test_project_initial(self):
        self.assertEqual(sl.project_initial("terminux"), "T")
        self.assertEqual(sl.project_initial("  sidetty"), "S")
        self.assertEqual(sl.project_initial("école"), "É")
        self.assertEqual(sl.project_initial("漢字"), "·")
        self.assertEqual(sl.project_initial("🚀app"), "·")
        self.assertEqual(sl.project_initial(""), "·")
        self.assertEqual(sl.project_initial("   "), "·")

    def test_git_changes_badge(self):
        self.assertEqual(sl.git_changes_badge(0), "✓")
        self.assertEqual(sl.git_changes_badge(1), "±1")
        self.assertEqual(sl.git_changes_badge(7), "±7")
        self.assertEqual(sl.git_changes_badge(42), "±42")
        self.assertEqual(sl.git_changes_badge(99), "±99")
        self.assertEqual(sl.git_changes_badge(100), "99+")
        self.assertEqual(sl.git_changes_badge(500), "99+")

    def test_agents_rail_badge(self):
        self.assertEqual(sl.agents_rail_badge(1), "⚙1")
        self.assertEqual(sl.agents_rail_badge(9), "⚙9")
        self.assertEqual(sl.agents_rail_badge(10), "⚙+")

    def test_visible_project_indices_keeps_active_visible(self):
        self.assertEqual(sl.visible_project_indices(0, None, 5), [])
        self.assertEqual(sl.visible_project_indices(4, 1, 0), [])
        self.assertEqual(sl.visible_project_indices(3, 1, 5), [0, 1, 2])
        self.assertEqual(sl.visible_project_indices(6, 0, 3), [0, 1, 2])
        self.assertEqual(sl.visible_project_indices(6, 2, 3), [0, 1, 2])
        self.assertEqual(sl.visible_project_indices(6, 3, 3), [1, 2, 3])
        self.assertEqual(sl.visible_project_indices(6, 5, 3), [3, 4, 5])
        self.assertEqual(sl.visible_project_indices(6, 4, 1), [4])
        self.assertEqual(sl.visible_project_indices(6, None, 3), [0, 1, 2])

    def test_max_rail_projects(self):
        self.assertIsNone(sl.max_rail_projects(0, False, False))
        self.assertGreaterEqual(sl.max_rail_projects(50, True, True), 1)
        without_bottom = sl.max_rail_projects(400, False, False)
        with_bottom = sl.max_rail_projects(400, True, True)
        self.assertGreater(without_bottom, with_bottom)


class CollapsedCardsLogicTest(unittest.TestCase):
    def test_normalize_and_serialize(self):
        self.assertEqual(sl.normalize_collapsed_cards(None), set())
        self.assertEqual(sl.normalize_collapsed_cards("projects"), set())
        self.assertEqual(
            sl.normalize_collapsed_cards(["graph", "unknown", 42, "projects", "graph"]),
            {"projects", "graph"},
        )
        self.assertEqual(
            sl.serialize_collapsed_cards({"graph", "projects"}),
            ["projects", "graph"],
        )

    def test_state_json_compatibility_and_round_trip(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "state.json"
            # Ancien fichier sans les nouvelles clés.
            path.write_text(json.dumps({"projects": ["/tmp/demo"], "sidebar_width": 320}), encoding="utf-8")
            legacy = json.loads(path.read_text(encoding="utf-8"))
            self.assertFalse(bool(legacy.get("sidebar_collapsed", False)))
            self.assertEqual(sl.normalize_collapsed_cards(legacy.get("collapsed_cards", [])), set())

            # Écriture et relecture avec les nouvelles clés.
            legacy["sidebar_collapsed"] = True
            legacy["collapsed_cards"] = sl.serialize_collapsed_cards({"git", "projects"})
            path.write_text(json.dumps(legacy, indent=2), encoding="utf-8")
            reloaded = json.loads(path.read_text(encoding="utf-8"))
            self.assertTrue(reloaded["sidebar_collapsed"])
            self.assertEqual(sl.normalize_collapsed_cards(reloaded["collapsed_cards"]), {"projects", "git"})


if __name__ == "__main__":
    unittest.main()
