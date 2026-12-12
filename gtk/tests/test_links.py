"""Tests de détection de liens, résolution de chemins, expressions VTE et étiquettes (sans gi)."""

from pathlib import Path
import os
import re
import tempfile
import tomllib
import unittest

from sidetty.text import links

REPO_ROOT = Path(__file__).resolve().parents[2]
CASES_PATH = REPO_ROOT / "tests" / "fixtures" / "links" / "cases.toml"


def _load_cases():
    data = tomllib.loads(CASES_PATH.read_text(encoding="utf-8"))
    return data["case"]


class LinksFixturesTest(unittest.TestCase):
    def test_shared_fixtures_find_links(self):
        cases = _load_cases()
        self.assertGreaterEqual(len(cases), 30)

        for case in cases:
            name = case["name"]
            line = case["line"]
            expected = [
                links.Link(
                    kind=item["kind"],
                    start=item["start"],
                    end=item["end"],
                    text=item["text"],
                    line=item.get("line"),
                    col=item.get("col"),
                )
                for item in case["links"]
            ]
            with self.subTest(case=name):
                self.assertEqual(links.find_links(line), expected)

    def test_vte_regexes_match_shared_fixtures(self):
        url_re = re.compile(links.URL_REGEX, re.IGNORECASE)
        path_re = re.compile(links.PATH_REGEX)
        commit_re = re.compile(links.COMMIT_REGEX)

        def overlaps(spans, start, end):
            return any(start < e and s < end for s, e in spans)

        for case in _load_cases():
            name = case["name"]
            line = case["line"]
            with self.subTest(case=name):
                occupied = []
                got_paths = []
                got_commits = []

                for m in url_re.finditer(line):
                    occupied.append((m.start(), m.end()))
                for m in path_re.finditer(line):
                    if not overlaps(occupied, m.start(), m.end()):
                        occupied.append((m.start(), m.end()))
                        got_paths.append((m.start(), m.end()))
                for m in commit_re.finditer(line):
                    if not overlaps(occupied, m.start(), m.end()):
                        occupied.append((m.start(), m.end()))
                        got_commits.append((m.start(), m.end()))

                exp_paths = [(item["start"], item["end"]) for item in case["links"] if item["kind"] == "path"]
                exp_commits = [(item["start"], item["end"]) for item in case["links"] if item["kind"] == "commit"]
                self.assertEqual(got_paths, exp_paths, f"chemins différents pour {line!r}")
                self.assertEqual(got_commits, exp_commits, f"commits différents pour {line!r}")

    def test_resolve_path_candidates_prefixes_home_and_jail(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            home = base / "home"
            proj = home / "proj"
            sub = proj / "sub"
            outside = base / "outside"
            (proj / "src").mkdir(parents=True)
            sub.mkdir(parents=True)
            outside.mkdir(parents=True)
            (proj / "src" / "app.rs").write_text("fn main() {}\n", encoding="utf-8")
            (proj / "root.txt").write_text("r\n", encoding="utf-8")
            (sub / "local.rs").write_text("l\n", encoding="utf-8")
            (sub / "root.txt").write_text("sub\n", encoding="utf-8")
            (outside / "secret.txt").write_text("no\n", encoding="utf-8")

            proj_real = os.path.realpath(proj)

            # Priorité à cwd sur project_root quand les deux existent.
            self.assertEqual(
                links.resolve_path("root.txt", sub, proj, home=home),
                (os.path.join(proj_real, "sub", "root.txt"), "sub/root.txt"),
            )
            # Repli sur project_root quand absent de cwd.
            self.assertEqual(
                links.resolve_path("src/app.rs", sub, proj, home=home),
                (os.path.join(proj_real, "src", "app.rs"), "src/app.rs"),
            )
            # Préfixes a/ et b/ (sortie de git diff).
            self.assertEqual(
                links.resolve_path("a/src/app.rs", sub, proj, home=home),
                (os.path.join(proj_real, "src", "app.rs"), "src/app.rs"),
            )
            self.assertEqual(
                links.resolve_path("b/local.rs", sub, proj, home=home),
                (os.path.join(proj_real, "sub", "local.rs"), "sub/local.rs"),
            )
            # Un vrai fichier dans a/ l'emporte sur le retrait du préfixe.
            (proj / "a" / "src").mkdir(parents=True)
            (proj / "a" / "src" / "app.rs").write_text("real a\n", encoding="utf-8")
            self.assertEqual(
                links.resolve_path("a/src/app.rs", sub, proj, home=home),
                (os.path.join(proj_real, "a", "src", "app.rs"), "a/src/app.rs"),
            )
            # Chemin absolu et ~/… à l'intérieur du projet.
            self.assertEqual(
                links.resolve_path(str(proj / "src" / "app.rs"), sub, proj, home=home),
                (os.path.join(proj_real, "src", "app.rs"), "src/app.rs"),
            )
            self.assertEqual(
                links.resolve_path("~/proj/src/app.rs", sub, proj, home=home),
                (os.path.join(proj_real, "src", "app.rs"), "src/app.rs"),
            )
            # Dossier, inexistant, sortie du projet (.. ou lien symbolique) → None.
            self.assertIsNone(links.resolve_path("src", proj, proj, home=home))
            self.assertIsNone(links.resolve_path("absent.rs", proj, proj, home=home))
            self.assertIsNone(links.resolve_path("../../outside/secret.txt", proj, proj, home=home))
            self.assertIsNone(links.resolve_path(str(outside / "secret.txt"), proj, proj, home=home))

            os.symlink(outside / "secret.txt", proj / "escape.txt")
            self.assertIsNone(links.resolve_path("escape.txt", proj, proj, home=home))

            os.symlink(proj / "src" / "app.rs", proj / "inside_link.rs")
            self.assertEqual(
                links.resolve_path("inside_link.rs", proj, proj, home=home),
                (os.path.join(proj_real, "src", "app.rs"), "src/app.rs"),
            )

    def test_hint_labels_single_double_and_cap(self):
        self.assertEqual(links.hint_labels(0), [])
        self.assertEqual(links.hint_labels(1), ["a"])
        self.assertEqual(links.hint_labels(5), ["a", "s", "d", "f", "j"])

        single = links.hint_labels(26)
        self.assertEqual(len(single), 26)
        self.assertEqual(single[0], "a")
        self.assertEqual(single[25], "m")

        double = links.hint_labels(27)
        self.assertEqual(len(double), 27)
        self.assertEqual(double[0], "aa")
        self.assertEqual(double[1], "as")
        self.assertEqual(double[25], "am")
        self.assertEqual(double[26], "sa")

        capped = links.hint_labels(700)
        self.assertEqual(len(capped), 676)
        self.assertEqual(capped[0], "aa")
        self.assertEqual(capped[675], "mm")

    def test_extract_visible_links_ascii_wide_and_wrapped(self):
        # Ligne simple avec URL, chemin et commit + préfixe CJK (largeur 2 par caractère).
        rows = [
            (0, "漢字 src/app.rs:12 et 5a3f9c2\n"),
            # Ligne repliée sur 10 colonnes : « https://ex » + « ample.com\n »
            (1, "https://ex"),
            (2, "ample.com\n"),
        ]
        found = links.extract_visible_links(rows, col_count=10)
        self.assertEqual(len(found), 3)

        link0, segs0 = found[0]
        self.assertEqual((link0.kind, link0.text, link0.line), ("path", "src/app.rs", 12))
        # « 漢字 » = cols 0..4, espace = col 4, chemin = cols 5..18 (longueur 13).
        self.assertEqual(segs0, [(0, 5, 13)])

        link1, segs1 = found[1]
        self.assertEqual((link1.kind, link1.text), ("commit", "5a3f9c2"))
        self.assertEqual(segs1, [(0, 22, 7)])

        link2, segs2 = found[2]
        self.assertEqual((link2.kind, link2.text), ("url", "https://example.com"))
        self.assertEqual(segs2, [(1, 0, 10), (2, 0, 9)])


if __name__ == "__main__":
    unittest.main()
