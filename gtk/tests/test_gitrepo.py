"""Tests unitaires et d'intégration légère pour sidetty.gitrepo (sans gi)."""

import os
import tempfile
import unittest
from pathlib import Path

from sidetty.gitrepo import Repo, parse_decorations, parse_status, run_git


class ParseStatusTest(unittest.TestCase):
    def test_headers_and_entries(self):
        data = "\0".join(
            [
                "# branch.oid 0123456789abcdef",
                "# branch.head main",
                "# branch.upstream origin/main",
                "# branch.ab +2 -1",
                "# stash 3",
                "1 M. N... 100644 100644 100644 aaa bbb src/lib.py",
                "1 .M N... 100644 100644 100644 aaa bbb doc/notes.md",
                "1 AM N... 100644 100644 100644 aaa bbb fichier avec espaces & accents é.txt",
                "2 R. N... 100644 100644 100644 aaa bbb R100 nouveau.py",
                "ancien.py",
                "u UU N... 100644 100644 100644 100644 aaa bbb ccc conflit.py",
                "? non_suivi.txt",
                "? A_tri.txt",
                "",
            ]
        ).encode("utf-8")

        st = parse_status(data)
        self.assertEqual(st.oid, "0123456789abcdef")
        self.assertEqual(st.branch, "main")
        self.assertEqual(st.upstream, "origin/main")
        self.assertEqual((st.ahead, st.behind, st.stash_count), (2, 1, 3))

        self.assertEqual([c.path for c in st.staged], [
            "fichier avec espaces & accents é.txt",
            "nouveau.py",
            "src/lib.py",
        ])
        self.assertEqual(st.staged[1].orig_path, "ancien.py")
        self.assertEqual([c.path for c in st.unstaged], [
            "doc/notes.md",
            "fichier avec espaces & accents é.txt",
        ])
        self.assertEqual(len(st.conflicts), 1)
        self.assertEqual(st.conflicts[0].path, "conflit.py")
        self.assertEqual([c.path for c in st.untracked], ["A_tri.txt", "non_suivi.txt"])

    def test_initial_detached_and_malformed(self):
        data = "\0".join(
            [
                "# branch.oid (initial)",
                "# branch.head (detached)",
                "#",
                "# branch.ab +x",
                "# stash nope",
                "?",
                "? ",
                "1 M",
                "1 M N... 100644 100644 100644 aaa bbb court.py",
                "2 R",
                "u UU",
                "",
            ]
        ).encode("utf-8")

        st = parse_status(data)
        self.assertIsNone(st.oid)
        self.assertIsNone(st.branch)
        self.assertTrue(st.initial)
        self.assertTrue(st.detached)
        self.assertFalse(st.has_changes)
        self.assertEqual(parse_status(b"").total, 0)


class ParseDecorationsTest(unittest.TestCase):
    def test_decorations(self):
        refs = parse_decorations(
            "HEAD -> refs/heads/main, tag: refs/tags/v1.0, refs/heads/dev, "
            "refs/remotes/origin/main, refs/remotes/origin/HEAD"
        )
        self.assertEqual(
            refs,
            [
                ("head", "main"),
                ("tag", "v1.0"),
                ("branch", "dev"),
                ("remote", "origin/main"),
            ],
        )
        self.assertEqual(parse_decorations("HEAD"), [("head", "HEAD")])
        self.assertEqual(parse_decorations(""), [])


class RepoIntegrationTest(unittest.TestCase):
    def test_init_stage_commit_lifecycle(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Repo(tmp)
            # La découverte ne tourne pas dans __init__ (hors fil UI).
            self.assertFalse(repo.discovered)
            self.assertFalse(repo.is_repo)

            self.assertFalse(repo.discover())
            self.assertTrue(repo.discovered)
            self.assertFalse(repo.is_repo)

            repo.init()
            self.assertTrue(repo.is_repo)
            self.assertEqual(os.path.realpath(repo.root), os.path.realpath(tmp))

            # Configuration locale au dépôt temporaire uniquement.
            run_git(["config", "user.name", "Test Sidetty"], repo.root)
            run_git(["config", "user.email", "test@example.invalid"], repo.root)
            run_git(["config", "commit.gpgsign", "false"], repo.root)

            file_path = Path(tmp) / "bonjour.txt"
            file_path.write_text("salut\n", encoding="utf-8")

            st = repo.status()
            self.assertEqual([c.path for c in st.untracked], ["bonjour.txt"])

            repo.stage(["bonjour.txt"])
            st = repo.status()
            self.assertEqual([c.path for c in st.staged], ["bonjour.txt"])
            self.assertEqual(st.untracked, [])

            repo.commit("Premier commit")
            st = repo.status()
            self.assertFalse(st.has_changes)
            self.assertIsNotNone(st.oid)

            # Recherche de commit par SHA court ou complet ; rejet d'un inconnu ou d'un blob.
            found_short = repo.lookup_commit(st.oid[:7])
            self.assertIsNotNone(found_short)
            self.assertEqual(found_short.sha, st.oid)
            self.assertEqual(found_short.subject, "Premier commit")
            self.assertEqual(found_short.author, "Test Sidetty")

            found_full = repo.lookup_commit(st.oid)
            self.assertIsNotNone(found_full)
            self.assertEqual(found_full.sha, st.oid)

            blob_sha = run_git(["rev-parse", "HEAD:bonjour.txt"], repo.root).stdout.decode().strip()
            self.assertIsNone(repo.lookup_commit("0000000"))
            self.assertIsNone(repo.lookup_commit(blob_sha))


if __name__ == "__main__":
    unittest.main()
