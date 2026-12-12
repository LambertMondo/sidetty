"""Branches locales sous chaque dépôt (mêmes cas partagés que la version terminal, sans gi), et
noms de branche piégés passés à git sans être lus comme des options."""

import os
import subprocess
import tempfile
import tomllib
import unittest
from pathlib import Path

from sidetty import git as gitrepo
from sidetty.git import worktree
from sidetty.ui.dialogs import branch_menu

REPO_ROOT = Path(__file__).resolve().parents[2]
CASES = tomllib.loads((REPO_ROOT / "tests" / "fixtures" / "branches" / "cases.toml").read_text(encoding="utf-8"))


def _git(cwd, *args):
    env = dict(os.environ, GIT_AUTHOR_NAME="demo", GIT_AUTHOR_EMAIL="demo@example.invalid",
               GIT_COMMITTER_NAME="demo", GIT_COMMITTER_EMAIL="demo@example.invalid")
    for key in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
        env.pop(key, None)
    return subprocess.run(["git", *args], cwd=cwd, env=env, check=True, capture_output=True, text=True).stdout


class SharedCasesTest(unittest.TestCase):
    def test_parse(self):
        self.assertGreaterEqual(len(CASES["parse"]), 5)
        for case in CASES["parse"]:
            with self.subTest(case=case["name"]):
                got = gitrepo.parse_local_branches(case["output"], case["repo"])
                expected = [
                    gitrepo.LocalBranch(e["name"], e["current"], e["worktree"] or None, e["date"]) for e in case["expected"]
                ]
                self.assertEqual(got, expected)

    def test_rows(self):
        for case in CASES["rows"]:
            with self.subTest(case=case["name"]):
                projects = [(path, of or None) for path, of in case["projects"]]
                got = worktree.project_rows(projects, case["expanded"], case["branches"], case["expanded_branches"])
                self.assertEqual([list(r) for r in got], case["rows"])

    def test_menu(self):
        for case in CASES["menu"]:
            ids = branch_menu.entry_ids(case["state"] == "current", case["state"] == "worktree")
            self.assertEqual(ids, case["expected"], case["state"])
            for entry in ids:
                self.assertIn(entry, branch_menu.LABELS)
        # Un clic n'est jamais une bascule : la bascule n'est jamais la première entrée.
        for current in (False, True):
            for has_worktree in (False, True):
                self.assertNotEqual(branch_menu.entry_ids(current, has_worktree)[0], "switch")

    def test_display(self):
        for case in CASES["display"]:
            self.assertEqual(gitrepo.display_ref(case["raw"]), case["shown"], repr(case["raw"]))


class HostileNamesTest(unittest.TestCase):
    """Vrai dépôt : branches dont le nom ressemble à une option ou à du shell."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.base = os.path.realpath(self._tmp.name)
        self.root = os.path.join(self.base, "acme-api")
        os.makedirs(self.root)
        _git(self.root, "init", "-q", "-b", "main")
        Path(self.root, "README.md").write_text("# demo\n")
        _git(self.root, "add", ".")
        _git(self.root, "commit", "-q", "-m", "init")
        # Pas d'espace dans un nom de branche ; un shell remplacerait ${IFS} par un espace.
        for name in ("--orphan=evil", "-x", "x`touch${IFS}PWNED`", "a|touch${IFS}PWNED2", "y$(touch${IFS}PWNED3)", "feat/login"):
            _git(self.root, "update-ref", f"refs/heads/{name}", "HEAD")
        self.repo = gitrepo.Repo(self.root)
        self.repo.discover()

    def tearDown(self):
        self._tmp.cleanup()

    def _current(self):
        return _git(self.root, "branch", "--show-current").strip()

    def _no_pwned(self):
        for dirpath, _dirs, files in os.walk(self.base):
            self.assertFalse([f for f in files if f.startswith("PWNED")], dirpath)

    def test_local_branches(self):
        _git(self.root, "worktree", "add", "-q", os.path.join(self.base, "acme-api.feat-login"), "feat/login")
        branches = {b.name: b for b in self.repo.local_branches()}
        self.assertEqual(
            set(branches), {"main", "--orphan=evil", "-x", "x`touch${IFS}PWNED`", "a|touch${IFS}PWNED2", "y$(touch${IFS}PWNED3)", "feat/login"}
        )
        self.assertTrue(branches["main"].current)
        self.assertIsNone(branches["main"].worktree_path)
        self.assertEqual(os.path.realpath(branches["feat/login"].worktree_path), os.path.join(self.base, "acme-api.feat-login"))
        self.assertIsNone(branches["-x"].worktree_path)
        self._no_pwned()

    def test_switch_takes_the_name_as_a_branch(self):
        self.repo.switch("--orphan=evil")
        self.assertEqual(self._current(), "--orphan=evil")
        self.assertTrue(Path(self.root, "README.md").exists(), "pas de branche orpheline vidée")
        self.assertNotIn("evil", _git(self.root, "branch", "--format=%(refname:short)").split())
        self.repo.switch("-x")
        self.assertEqual(self._current(), "-x")
        self.repo.switch("x`touch${IFS}PWNED`")
        self.assertEqual(self._current(), "x`touch${IFS}PWNED`")
        self.repo.switch("y$(touch${IFS}PWNED3)")
        self.assertEqual(self._current(), "y$(touch${IFS}PWNED3)")
        self._no_pwned()

    def test_delete_and_merge_take_the_name_as_a_branch(self):
        self.repo.delete_branch("-x")
        self.assertNotIn("-x", _git(self.root, "branch", "--format=%(refname:short)").split("\n"))
        self.repo.merge("a|touch${IFS}PWNED2")
        self._no_pwned()

    def test_merge_and_push_use_full_refs(self):
        """Ni l'étiquette du même nom qu'une branche, ni `+wip` lu comme la poussée forcée de `wip`."""
        remote = os.path.join(self.base, "acme-api.git")
        _git(self.base, "init", "-q", "--bare", remote)
        _git(self.root, "remote", "add", "origin", remote)

        def commit_file(name):
            Path(self.root, name).write_text("demo\n")
            _git(self.root, "add", ".")
            _git(self.root, "commit", "-q", "-m", name)

        def rev(ref, cwd):
            return subprocess.run(["git", "rev-parse", "--verify", "-q", ref], cwd=cwd, capture_output=True, text=True).stdout.strip()

        # Branche `v1.0` et étiquette `v1.0` sur deux commits différents.
        _git(self.root, "switch", "-q", "-c", "v1.0")
        commit_file("branch.txt")
        _git(self.root, "switch", "-q", "-c", "other", "main")
        commit_file("tag.txt")
        _git(self.root, "tag", "v1.0")
        _git(self.root, "switch", "-q", "main")
        # Nom tel que le donne la liste de la carte Git (pas `heads/v1.0`).
        branch = next(b for b in self.repo.branches() if not b.remote and b.name.endswith("v1.0"))
        self.assertEqual(branch.name, "v1.0")
        self.repo.merge(branch.name, remote=branch.remote)
        self.assertTrue(Path(self.root, "branch.txt").exists())
        self.assertFalse(Path(self.root, "tag.txt").exists(), "étiquette fusionnée à la place de la branche")

        # `wip` déjà poussée ; `+wip`, sans branche suivie, ne doit pas l'écraser.
        _git(self.root, "push", "-q", "origin", "refs/heads/other:refs/heads/wip")
        _git(self.root, "branch", "wip", "main")
        _git(self.root, "switch", "-q", "-c", "+wip")
        commit_file("plus.txt")
        self.repo.push()
        self.assertEqual(rev("refs/heads/wip", remote), rev("other", self.root), "`wip` distante écrasée")
        self.assertEqual(rev("refs/heads/+wip", remote), rev("HEAD", self.root))
        self.assertEqual(rev("@{upstream}", self.root), rev("refs/remotes/origin/+wip", self.root))

    def test_worktree_on_a_dash_branch_is_not_an_option(self):
        folder = os.path.join(self.base, "acme-api.--orphan=evil")
        worktree.add_worktree(self.root, "--orphan=evil", folder, worktree.AddMode.EXISTING_LOCAL)
        self.assertTrue(Path(folder, "README.md").exists())
        # git ouvre un worktree détaché sur le commit de la branche, sans créer de branche « evil ».
        self.assertNotIn("evil", _git(self.root, "branch", "--format=%(refname:short)").split())
        worktree.remove_worktree(self.root, folder)
        self.assertFalse(os.path.exists(folder))

    def test_new_branch_mode_opens_an_existing_branch(self):
        # Fenêtre validée avant d'avoir lu la liste : « nouvelle » branche qui existe déjà.
        folder = os.path.join(self.base, "acme-api.feat-login")
        worktree.add_worktree(self.root, "feat/login", folder, worktree.AddMode.NEW_BRANCH)
        self.assertEqual(_git(folder, "branch", "--show-current").strip(), "feat/login")


if __name__ == "__main__":
    unittest.main()
