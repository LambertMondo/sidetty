"""Tests de correspondance approximative (cas partagés avec tui/src/files/fuzzy.rs, sans gi)."""

from pathlib import Path
import tomllib
import unittest

from sidetty.files import fuzzy

REPO_ROOT = Path(__file__).resolve().parents[2]
CASES_PATH = REPO_ROOT / "tests" / "fixtures" / "fuzzy" / "cases.toml"


class FuzzyFixturesTest(unittest.TestCase):
    def test_shared_fuzzy_fixtures(self):
        data = tomllib.loads(CASES_PATH.read_text(encoding="utf-8"))
        cases = data["case"]
        self.assertGreaterEqual(len(cases), 15)

        for case in cases:
            name = case["name"]
            query = case["query"]
            paths = case["paths"]
            limit = case.get("limit", fuzzy.MAX_RESULTS)
            expected = case["expected"]
            expected_line = case.get("expected_line")
            with self.subTest(case=name):
                _, line = fuzzy.parse_query(query)
                self.assertEqual(line, expected_line)
                indices = fuzzy.rank(query, paths, limit)
                got = [paths[i] for i in indices]
                self.assertEqual(got, expected)

    def test_cap_at_200_results(self):
        paths = [f"src/file_{i:03d}.rs" for i in range(260)]
        res = fuzzy.rank("file", paths, 500)
        self.assertEqual(len(res), fuzzy.MAX_RESULTS)
        self.assertEqual(paths[res[0]], "src/file_000.rs")
        self.assertEqual(paths[res[199]], "src/file_199.rs")

    def test_parse_query_edge_cases(self):
        self.assertEqual(fuzzy.parse_query(""), ([], None))
        self.assertEqual(fuzzy.parse_query("   "), ([], None))
        self.assertEqual(fuzzy.parse_query(":42"), ([], 42))
        self.assertEqual(fuzzy.parse_query("src/app.rs:12"), (["src/app.rs"], 12))
        self.assertEqual(fuzzy.parse_query("Été café :9"), (["ete", "cafe"], 9))
        self.assertEqual(fuzzy.parse_query("app.rs:0"), (["app.rs:0"], None))
        self.assertEqual(fuzzy.parse_query("app.rs:abc"), (["app.rs:abc"], None))
        self.assertEqual(fuzzy.parse_query("app.rs:"), (["app.rs:"], None))


if __name__ == "__main__":
    unittest.main()
