"""Tests unitaires pour sidetty.graph (sans gi)."""

import unittest

from sidetty.gitrepo import Commit
from sidetty.graph import build_graph, visible_lanes


def _commit(sha, parents):
    return Commit(
        sha=sha,
        parents=list(parents),
        author="Alice",
        email="alice@example.invalid",
        date=1_700_000_000,
        refs=[],
        subject=f"commit {sha}",
    )


class BuildGraphTest(unittest.TestCase):
    def test_linear_history(self):
        commits = [_commit("c3", ["c2"]), _commit("c2", ["c1"]), _commit("c1", [])]
        rows, lanes = build_graph(commits)
        self.assertEqual(len(rows), 3)
        self.assertEqual(lanes, 1)
        self.assertTrue(all(r.col == 0 for r in rows))
        self.assertFalse(rows[0].is_merge)

    def test_merge_commit(self):
        commits = [
            _commit("m", ["a", "b"]),
            _commit("b", ["base"]),
            _commit("a", ["base"]),
            _commit("base", []),
        ]
        rows, lanes = build_graph(commits)
        self.assertEqual(len(rows), 4)
        self.assertGreaterEqual(lanes, 2)
        self.assertEqual(rows[0].col, 0)
        self.assertTrue(rows[0].is_merge)
        self.assertNotEqual(rows[1].col, rows[2].col)

    def test_parallel_branches(self):
        commits = [
            _commit("tip_a", ["base"]),
            _commit("tip_b", ["base"]),
            _commit("base", []),
        ]
        rows, lanes = build_graph(commits)
        self.assertEqual(len(rows), 3)
        self.assertGreaterEqual(lanes, 2)
        self.assertEqual(rows[0].col, 0)
        self.assertEqual(rows[1].col, 1)

    def test_visible_lanes_counts_only_the_rows_shown(self):
        # Deux branches parallèles en haut, puis une histoire linéaire.
        commits = [
            _commit("tip_a", ["base"]),
            _commit("tip_b", ["base"]),
            _commit("base", ["c1"]),
            _commit("c1", ["c0"]),
            _commit("c0", []),
        ]
        rows, lanes = build_graph(commits)
        self.assertGreaterEqual(lanes, 2)
        self.assertEqual(visible_lanes(rows), lanes)
        self.assertEqual(visible_lanes(rows[3:]), 1, "partie linéaire : un seul couloir")
        self.assertEqual(visible_lanes([]), 1)


if __name__ == "__main__":
    unittest.main()
