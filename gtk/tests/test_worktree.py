"""Tests des worktrees Git (cas partagés avec tui/src/git/worktree.rs et bout en bout, sans gi)."""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from sidetty import git as gitrepo
from sidetty.git import worktree

REPO_ROOT = Path(__file__).resolve().parents[2]
FIXTURES_DIR = REPO_ROOT / "tests" / "fixtures" / "worktrees"


def _git(cwd: Path, *args: str) -> None:
    env = dict(
        os.environ,
        GIT_AUTHOR_NAME="Test",
        GIT_AUTHOR_EMAIL="test@example.com",
        GIT_COMMITTER_NAME="Test",
        GIT_COMMITTER_EMAIL="test@example.com",
    )
    subprocess.run(["git", *args], cwd=cwd, env=env, check=True, capture_output=True)


def _to_worktrees(items: list[dict]) -> list[worktree.Worktree]:
    return [
        worktree.Worktree(
            path=w["path"],
            head=w["head"],
            branch=w["branch"],
            detached=w["detached"],
            prunable=w["prunable"],
            bare=w["bare"],
        )
        for w in items
    ]


class WorktreeTest(unittest.TestCase):
    def test_shared_worktree_fixtures(self):
        exp = json.loads((FIXTURES_DIR / "expected.json").read_text(encoding="utf-8"))

        rp_main = (FIXTURES_DIR / "rev-parse-main.txt").read_text(encoding="utf-8")
        self.assertEqual(worktree.main_repo_from_rev_parse(rp_main), exp["rev_parse_main"])

        rp_linked = (FIXTURES_DIR / "rev-parse-linked.txt").read_text(encoding="utf-8")
        self.assertEqual(worktree.main_repo_from_rev_parse(rp_linked), exp["rev_parse_linked"])

        porc_real = (FIXTURES_DIR / "porcelain-real.txt").read_text(encoding="utf-8")
        self.assertEqual(worktree.parse_porcelain(porc_real), _to_worktrees(exp["porcelain_real"]))

        porc_bare = (FIXTURES_DIR / "porcelain-bare.txt").read_text(encoding="utf-8")
        self.assertEqual(worktree.parse_porcelain(porc_bare), _to_worktrees(exp["porcelain_bare"]))

    def test_shared_error_fixtures(self):
        import tomllib

        cases = tomllib.loads((FIXTURES_DIR / "errors.toml").read_text(encoding="utf-8"))["case"]
        self.assertGreaterEqual(len(cases), 10)
        for case in cases:
            with self.subTest(case=case["name"]):
                expected = (case["kind"], case["value"]) if "kind" in case else None
                self.assertEqual(worktree.classify_error(case["stderr"]), expected)
                body = worktree.error_body(case["stderr"])
                if expected is None:
                    self.assertEqual(body, case["stderr"])
                else:
                    self.assertTrue(body.endswith(case["stderr"]) and len(body) > len(case["stderr"]))

    def test_default_folder_and_argv(self):
        self.assertEqual(worktree.default_folder("/srv/acme-api", "feat/auth"), "/srv/acme-api.feat-auth")
        self.assertEqual(worktree.default_folder("/srv/acme-api/", "fix/a/b"), "/srv/acme-api.fix-a-b")

        self.assertEqual(
            worktree.add_argv("feat/auth", "/srv/acme-api.feat-auth", worktree.AddMode.NEW_BRANCH),
            ["worktree", "add", "-b", "feat/auth", "--", "/srv/acme-api.feat-auth"],
        )
        self.assertEqual(
            worktree.add_argv("dev", "/srv/acme-api.dev", worktree.AddMode.EXISTING_LOCAL),
            ["worktree", "add", "--", "/srv/acme-api.dev", "dev"],
        )
        self.assertEqual(
            worktree.add_argv("origin/feat/login", "/srv/acme-api.feat-login", worktree.AddMode.REMOTE),
            ["worktree", "add", "--track", "-b", "feat/login", "--", "/srv/acme-api.feat-login", "origin/feat/login"],
        )
        rem = worktree.remove_argv("/srv/acme-api.dev")
        self.assertEqual(rem, ["worktree", "remove", "--", "/srv/acme-api.dev"])
        self.assertNotIn("--force", rem)
        self.assertNotIn("-f", rem)

    def test_end_to_end_create_list_and_remove_worktrees(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            origin = base / "origin.git"
            main_repo = base / "acme-api"
            origin.mkdir()
            main_repo.mkdir()

            _git(origin, "init", "--bare", "-q")
            _git(main_repo, "init", "-b", "main", "-q")
            (main_repo / "README.md").write_text("# acme\n", encoding="utf-8")
            _git(main_repo, "add", "README.md")
            _git(main_repo, "commit", "-q", "-m", "init")
            _git(main_repo, "remote", "add", "origin", str(origin))
            _git(main_repo, "push", "-q", "-u", "origin", "main")

            # Branche locale existante (non active).
            _git(main_repo, "branch", "local-feat")

            # Branche distante uniquement (`origin/feat/remote-x`).
            _git(main_repo, "checkout", "-q", "-b", "feat/remote-x")
            (main_repo / "remote.txt").write_text("r\n", encoding="utf-8")
            _git(main_repo, "add", "remote.txt")
            _git(main_repo, "commit", "-q", "-m", "remote work")
            _git(main_repo, "push", "-q", "origin", "feat/remote-x")
            _git(main_repo, "checkout", "-q", "main")
            _git(main_repo, "branch", "-D", "-q", "feat/remote-x")

            main_real = os.path.realpath(main_repo)
            self.assertIsNone(worktree.detect_main_repo(main_repo))

            # 1. Nouvelle branche.
            wt_new = Path(worktree.default_folder(main_repo, "feat/new-ui"))
            worktree.add_worktree(main_repo, "feat/new-ui", wt_new, worktree.AddMode.NEW_BRANCH)
            self.assertEqual(worktree.detect_main_repo(wt_new), main_real)

            # 2. Branche locale existante.
            wt_local = Path(worktree.default_folder(main_repo, "local-feat"))
            worktree.add_worktree(main_repo, "local-feat", wt_local, worktree.AddMode.EXISTING_LOCAL)
            self.assertEqual(worktree.detect_main_repo(wt_local), main_real)

            # 3. Branche distante.
            wt_remote = Path(worktree.default_folder(main_repo, "feat/remote-x"))
            worktree.add_worktree(main_repo, "origin/feat/remote-x", wt_remote, worktree.AddMode.REMOTE)
            self.assertEqual(worktree.detect_main_repo(wt_remote), main_real)

            # Liste complète : dépôt principal + 3 worktrees liés.
            listed = worktree.list_worktrees(main_repo)
            self.assertEqual(len(listed), 4)
            branches = {w.branch for w in listed}
            self.assertEqual(branches, {"main", "feat/new-ui", "local-feat", "feat/remote-x"})

            # Repo.discover renseigne worktree_of, et Repo.branches renseigne worktree_path.
            repo_main = gitrepo.Repo(main_repo)
            self.assertTrue(repo_main.discover())
            self.assertIsNone(repo_main.worktree_of)
            repo_wt = gitrepo.Repo(wt_new)
            self.assertTrue(repo_wt.discover())
            self.assertEqual(repo_wt.worktree_of, main_real)

            branch_map = {b.name: b for b in repo_main.branches()}
            self.assertTrue(branch_map["main"].current)
            self.assertFalse(branch_map["feat/new-ui"].current)
            self.assertEqual(os.path.realpath(branch_map["feat/new-ui"].worktree_path), os.path.realpath(wt_new))

            # Découverte des worktrees liés (ceux créés hors de sidetty, par exemple par un agent).
            git_dir = str(main_repo / ".git")
            linked = worktree.linked_worktrees(str(main_repo), git_dir)
            self.assertEqual(sorted(linked), sorted(os.path.realpath(p) for p in (wt_new, wt_local, wt_remote)))
            self.assertNotIn(main_real, linked)

            # Refus de suppression quand le worktree contient des modifications.
            (wt_new / "README.md").write_text("# modifié\n", encoding="utf-8")
            with self.assertRaises(gitrepo.GitError) as ctx:
                worktree.remove_worktree(main_repo, wt_new)
            self.assertTrue(str(ctx.exception))
            self.assertTrue(wt_new.exists())

            # Suppression propre de worktrees non modifiés.
            worktree.remove_worktree(main_repo, wt_local)
            self.assertFalse(wt_local.exists())
            worktree.remove_worktree(main_repo, wt_remote)
            self.assertFalse(wt_remote.exists())

            # Nettoyage puis suppression du premier worktree.
            (wt_new / "README.md").write_text("# acme\n", encoding="utf-8")
            worktree.remove_worktree(main_repo, wt_new)
            self.assertFalse(wt_new.exists())

            after = worktree.list_worktrees(main_repo)
            self.assertEqual(len(after), 1)
            self.assertEqual(after[0].branch, "main")
            self.assertEqual(worktree.linked_worktrees(str(main_repo), git_dir), [])

    def test_project_rows_group_two_or_more_worktrees(self):
        projects = [
            ("/tmp/acme-api", None),
            ("/tmp/acme-api-a", "/tmp/acme-api"),
            ("/tmp/acme-api-b", "/tmp/acme-api"),
            ("/tmp/billing-worker", None),
            ("/tmp/billing-worker-x", "/tmp/billing-worker"),
            ("/tmp/orphan-wt", "/tmp/closed-repo"),
        ]
        # Replié : la ligne de groupe remplace les deux worktrees ; un seul worktree reste affiché.
        self.assertEqual(
            worktree.project_rows(projects, []),
            [("project", 0), ("worktrees", "/tmp/acme-api", 2, False), ("project", 3), ("project", 4), ("project", 5)],
        )
        # Déplié : les worktrees suivent la ligne de groupe.
        self.assertEqual(
            worktree.project_rows(projects, ["/tmp/acme-api"]),
            [
                ("project", 0),
                ("worktrees", "/tmp/acme-api", 2, True),
                ("project", 1),
                ("project", 2),
                ("project", 3),
                ("project", 4),
                ("project", 5),
            ],
        )
        # Rail : une ligne par dépôt, worktrees compris (déplié ou non) ; l'orphelin garde la sienne.
        self.assertEqual(worktree.rail_groups(projects), [[0, 1, 2], [3, 4], [5]])

    def test_sync_worktrees_adds_new_and_reports_vanished(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = os.path.realpath(tmp)
            main = os.path.join(base, "acme-api")
            kept = os.path.join(base, "acme-api-kept")
            fresh = os.path.join(base, "acme-api-agent")
            dismissed = os.path.join(base, "acme-api-dismissed")
            vanished = os.path.join(base, "acme-api-vanished")
            other = os.path.join(base, "billing-worker-wt")
            for d in (main, kept, fresh, dismissed):
                os.mkdir(d)
            projects = [
                (main, None),
                (kept, main),
                (vanished, main),
                (other, os.path.join(base, "billing-worker")),
            ]
            add, gone = worktree.sync_worktrees(main, [kept, fresh, dismissed], projects, [dismissed])
            self.assertEqual(add, [fresh])
            self.assertEqual(gone, [vanished])

    def test_insert_index_mode_and_filter_helpers(self):
        main = "/srv/acme-api"
        other = "/srv/billing-worker"
        wt1 = "/srv/acme-api.feat-a"
        wt2 = "/srv/acme-api.feat-b"

        projects = [(main, None), (wt1, main), (other, None)]
        self.assertEqual(worktree.insert_index(projects, main), 2)
        self.assertEqual(worktree.insert_index([(other, None)], main), 1)

        self.assertEqual(
            worktree.resolve_add_mode("main", {"main", "dev"}, {"origin/main"}),
            worktree.AddMode.EXISTING_LOCAL,
        )
        self.assertEqual(
            worktree.resolve_add_mode("origin/feat/x", {"main"}, {"origin/feat/x"}),
            worktree.AddMode.REMOTE,
        )
        self.assertEqual(
            worktree.resolve_add_mode("feat/new", {"main"}, {"origin/main"}),
            worktree.AddMode.NEW_BRANCH,
        )
        self.assertEqual(worktree.folder_branch_name("origin/feat/x", worktree.AddMode.REMOTE), "feat/x")
        self.assertEqual(worktree.folder_branch_name("feat/new", worktree.AddMode.NEW_BRANCH), "feat/new")

        wts = [
            worktree.Worktree(path=main, branch="main"),
            worktree.Worktree(path=wt1, branch="feat-a"),
            worktree.Worktree(path=wt2, branch="feat-b"),
            worktree.Worktree(path="/srv/acme-api.gone", branch="gone", prunable=True),
            worktree.Worktree(path="/srv/acme-api.git", bare=True),
        ]
        openable = worktree.filter_openable_worktrees(wts, main, [main, wt1])
        self.assertEqual([w.path for w in openable], [wt2, "/srv/acme-api.gone"])
        self.assertTrue(openable[1].prunable)

    def test_gtk_palette_order_places_worktree_entries_after_prev_project(self):
        window_src = (REPO_ROOT / "gtk" / "sidetty" / "window.py").read_text(encoding="utf-8")
        p_prev = window_src.index('"Projet : précédent"')
        p_new = window_src.index('"Projet : nouveau worktree…"')
        p_open = window_src.index('"Projet : ouvrir un worktree…"')
        p_rem = window_src.index('"Projet : supprimer le worktree…"')
        p_proj = window_src.index('"Projet : ouvrir « {name} »"')
        self.assertTrue(p_prev < p_new < p_open < p_rem < p_proj)


if __name__ == "__main__":
    unittest.main()
