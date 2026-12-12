"""Tests de sidetty.files (mêmes scénarios que tui/src/files/mod.rs, sans gi)."""

import os
import subprocess
import tempfile
import unittest

from sidetty import files, git as gitrepo


def _write(path, content=""):
    with open(path, "w", encoding="utf-8") as fh:
        fh.write(content)


def _git(cwd, *args):
    env = dict(
        os.environ,
        GIT_AUTHOR_NAME="Test",
        GIT_AUTHOR_EMAIL="test@example.com",
        GIT_COMMITTER_NAME="Test",
        GIT_COMMITTER_EMAIL="test@example.com",
    )
    subprocess.run(["git", *args], cwd=cwd, env=env, check=True, capture_output=True)


class FilesTest(unittest.TestCase):
    def test_list_dir_sorting_hidden_symlinks_and_limit(self):
        with tempfile.TemporaryDirectory() as root:
            os.mkdir(os.path.join(root, ".git"))
            os.mkdir(os.path.join(root, ".github"))
            os.mkdir(os.path.join(root, "Beta"))
            os.mkdir(os.path.join(root, "alpha"))
            _write(os.path.join(root, ".gitignore"))
            _write(os.path.join(root, "Zebra.txt"))
            _write(os.path.join(root, "apple.md"))
            os.symlink(os.path.join(root, "alpha"), os.path.join(root, "link_dir"))
            os.symlink(os.path.join(root, "apple.md"), os.path.join(root, "link_file"))

            listing = files.list_dir(root, "")
            self.assertFalse(listing.unreadable)
            self.assertEqual(listing.truncated, 0)
            names = [e.name for e in listing.entries]
            self.assertNotIn(".git", names)
            self.assertEqual(names, [".github", "alpha", "Beta", "link_dir", ".gitignore", "apple.md", "link_file", "Zebra.txt"])

            by_name = {e.name: e for e in listing.entries}
            self.assertTrue(by_name["link_dir"].is_dir)
            self.assertTrue(by_name["link_dir"].is_symlink)
            self.assertFalse(by_name["link_dir"].can_expand)
            self.assertTrue(by_name["alpha"].can_expand)
            self.assertFalse(by_name["link_file"].is_dir)
            self.assertTrue(by_name["link_file"].is_symlink)

            big = os.path.join(root, "big")
            os.mkdir(big)
            for i in range(files.MAX_DIR_ENTRIES + 5):
                _write(os.path.join(big, f"f{i:04d}.txt"))
            big_listing = files.list_dir(root, "big")
            self.assertEqual(len(big_listing.entries), files.MAX_DIR_ENTRIES)
            self.assertEqual(big_listing.truncated, 5)

    def test_git_ignored_root_and_subfolder(self):
        with tempfile.TemporaryDirectory() as root:
            _git(root, "init", "-q")
            _write(os.path.join(root, ".gitignore"), "target/\n*.log\n")
            os.makedirs(os.path.join(root, "target", "debug"))
            _write(os.path.join(root, "target", "debug", "bin"), "x")
            _write(os.path.join(root, "app.log"), "x")
            _write(os.path.join(root, "tracked.txt"), "ok")
            os.makedirs(os.path.join(root, "sub", "target", "nested"))
            _write(os.path.join(root, "sub", "target", "nested", "a"), "x")
            _write(os.path.join(root, "sub", "debug.log"), "x")
            _write(os.path.join(root, "sub", "keep.rs"), "fn main() {}")
            _git(root, "add", ".gitignore", "tracked.txt", "sub/keep.rs")

            root_ign = files.git_ignored(root)
            self.assertTrue(files.is_ignored("target", root_ign))
            self.assertTrue(files.is_ignored("target/debug/bin", root_ign))
            self.assertTrue(files.is_ignored("app.log", root_ign))
            self.assertTrue(files.is_ignored("sub/debug.log", root_ign))
            self.assertTrue(files.is_ignored("sub/target/nested/a", root_ign))
            self.assertFalse(files.is_ignored("tracked.txt", root_ign))
            self.assertFalse(files.is_ignored("sub/keep.rs", root_ign))

            sub = os.path.join(root, "sub")
            sub_ign = files.git_ignored(sub)
            self.assertTrue(files.is_ignored("target", sub_ign))
            self.assertTrue(files.is_ignored("target/nested/a", sub_ign))
            self.assertTrue(files.is_ignored("debug.log", sub_ign))
            self.assertFalse(files.is_ignored("keep.rs", sub_ign))

            repo = gitrepo.Repo(sub)
            self.assertTrue(repo.discover())
            st = repo.status()
            fmap, ddirs = files.git_status_maps(sub, repo.root, st)
            self.assertEqual(fmap.get("keep.rs"), ("A", "staged"))
            self.assertNotIn("tracked.txt", fmap)
            self.assertEqual(ddirs, set())

            os.makedirs(os.path.join(sub, "pkg"))
            _write(os.path.join(sub, "pkg", "new.rs"), "x")
            st2 = repo.status()
            fmap2, ddirs2 = files.git_status_maps(sub, repo.root, st2)
            self.assertEqual(fmap2.get("pkg/new.rs"), ("U", "untracked"))
            self.assertIn("pkg", ddirs2)

    def test_list_markdown_in_git_repo_and_outside(self):
        with tempfile.TemporaryDirectory() as root:
            _git(root, "init", "-q")
            _write(os.path.join(root, ".gitignore"), "ignored.md\n")
            _write(os.path.join(root, "old.md"), "# old")
            _write(os.path.join(root, "NEW.MD"), "# new")
            _write(os.path.join(root, "deleted.md"), "# del")
            _write(os.path.join(root, "ignored.md"), "# ign")
            _write(os.path.join(root, "notes.txt"), "txt")
            # Dossiers cachés (skills d'outils d'IA, .github) : absents de l'onglet, suivis ou non.
            os.makedirs(os.path.join(root, ".agents", "skills", "review"))
            _write(os.path.join(root, ".agents", "skills", "review", "SKILL.md"), "# skill")
            os.makedirs(os.path.join(root, ".github"))
            _write(os.path.join(root, ".github", "release-notes.md"), "# notes")
            _git(root, "add", ".gitignore", "old.md", "deleted.md", ".github/release-notes.md")
            _git(root, "commit", "-q", "-m", "init")
            os.remove(os.path.join(root, "deleted.md"))

            os.utime(os.path.join(root, "old.md"), (1_700_000_000, 1_700_000_000))
            os.utime(os.path.join(root, "NEW.MD"), (1_700_000_500, 1_700_000_500))

            md_git = files.list_markdown_files(root, True)
            self.assertEqual([m.rel_path for m in md_git], ["NEW.MD", "old.md"])

        with tempfile.TemporaryDirectory() as ng:
            os.makedirs(os.path.join(ng, "node_modules", "pkg"))
            os.makedirs(os.path.join(ng, "target"))
            os.makedirs(os.path.join(ng, "docs"))
            _write(os.path.join(ng, "node_modules", "pkg", "readme.md"), "skip")
            _write(os.path.join(ng, "target", "out.md"), "skip")
            _write(os.path.join(ng, "docs", "guide.markdown"), "ok")
            os.makedirs(os.path.join(ng, ".claude", "agents"))
            _write(os.path.join(ng, ".claude", "agents", "reviewer.md"), "skip")
            _write(os.path.join(ng, "docs", ".draft.md"), "skip")

            md_nogit = files.list_markdown_files(ng, False)
            self.assertEqual([m.rel_path for m in md_nogit], ["docs/guide.markdown"])

    def test_read_preview_edge_cases(self):
        with tempfile.TemporaryDirectory() as root:
            missing = files.read_preview(os.path.join(root, "absent.md"))
            self.assertEqual(missing.kind, "error")

            bin_path = os.path.join(root, "bin.dat")
            with open(bin_path, "wb") as fh:
                fh.write(b"abc\x00def")
            self.assertEqual(files.read_preview(bin_path).kind, "binary")

            bad_path = os.path.join(root, "bad.txt")
            with open(bad_path, "wb") as fh:
                fh.write(b"bonjour \xff\xfe fin")
            bad = files.read_preview(bad_path)
            self.assertEqual(bad.kind, "text")
            self.assertFalse(bad.is_markdown)
            self.assertIn("\ufffd", bad.text)
            self.assertTrue(bad.text.startswith("bonjour "))

            ctrl_path = os.path.join(root, "ctrl.log")
            with open(ctrl_path, "wb") as fh:
                fh.write(b"\x1b[31mrouge\x1b[0m\r\nbip\x07\xc2\x94 fin\ttab")
            self.assertEqual(files.read_preview(ctrl_path).text, "rouge\nbip fin\ttab")

            huge_path = os.path.join(root, "huge.md")
            with open(huge_path, "wb") as fh:
                fh.write(b"a" * (files.MAX_PREVIEW_BYTES + 10))
            self.assertEqual(files.read_preview(huge_path).kind, "too_large")

    def test_list_project_files_in_git_repo_and_outside(self):
        with tempfile.TemporaryDirectory() as root:
            _git(root, "init", "-q")
            _write(os.path.join(root, ".gitignore"), "*.log\nignored_dir/\n")
            os.makedirs(os.path.join(root, "src"))
            os.makedirs(os.path.join(root, "ignored_dir"))
            _write(os.path.join(root, "src", "main.rs"), "fn main() {}\n")
            _write(os.path.join(root, "deleted.txt"), "gone\n")
            _write(os.path.join(root, "untracked.md"), "# new\n")
            _write(os.path.join(root, "debug.log"), "ign\n")
            _write(os.path.join(root, "ignored_dir", "secret.txt"), "ign\n")
            os.symlink(os.path.join(root, "src", "main.rs"), os.path.join(root, "link_file.rs"))
            os.symlink(os.path.join(root, "src"), os.path.join(root, "link_dir"))
            os.symlink(os.path.join(root, "missing_target.txt"), os.path.join(root, "broken_link.txt"))
            _git(root, "add", ".gitignore", "src/main.rs", "deleted.txt", "link_file.rs", "link_dir", "broken_link.txt")
            _git(root, "commit", "-q", "-m", "init")
            os.remove(os.path.join(root, "deleted.txt"))

            files_git = files.list_project_files(root, True)
            self.assertEqual(files_git, [".gitignore", "link_file.rs", "src/main.rs", "untracked.md"])

        with tempfile.TemporaryDirectory() as ng:
            os.makedirs(os.path.join(ng, "node_modules", "pkg"))
            os.makedirs(os.path.join(ng, "target"))
            os.makedirs(os.path.join(ng, "src"))
            _write(os.path.join(ng, "node_modules", "pkg", "index.js"), "skip")
            _write(os.path.join(ng, "target", "out.bin"), "skip")
            _write(os.path.join(ng, "src", "app.py"), "ok")
            _write(os.path.join(ng, "README.md"), "# doc")
            os.symlink(os.path.join(ng, "README.md"), os.path.join(ng, "link.md"))

            files_nogit = files.list_project_files(ng, False)
            self.assertEqual(files_nogit, ["README.md", "src/app.py"])

    def test_preview_rejects_fifo_and_markdown_dedups_conflicts(self):
        with tempfile.TemporaryDirectory() as root:
            fifo = os.path.join(root, "pipe.md")
            os.mkfifo(fifo)
            # Ne bloque pas sur un tube nommé et l'écarte du parcours Markdown.
            self.assertEqual(files.read_preview(fifo).kind, "error")
            self.assertEqual(files.list_markdown_files(root, False), [])

        with tempfile.TemporaryDirectory() as repo:
            _git(repo, "init", "-q")
            _git(repo, "config", "user.name", "Test")
            _git(repo, "config", "user.email", "test@example.com")
            _write(os.path.join(repo, "README.md"), "base\n")
            _git(repo, "add", "README.md")
            _git(repo, "commit", "-q", "-m", "base")
            _git(repo, "checkout", "-q", "-b", "other")
            _write(os.path.join(repo, "README.md"), "other\n")
            _git(repo, "commit", "-q", "-am", "other")
            _git(repo, "checkout", "-q", "-")
            _write(os.path.join(repo, "README.md"), "main\n")
            _git(repo, "commit", "-q", "-am", "main")
            # Crée un conflit de fusion (plusieurs stages dans `git ls-files`).
            subprocess.run(["git", "merge", "other"], cwd=repo, capture_output=True, check=False)
            mds = files.list_markdown_files(repo, True)
            self.assertEqual([m.rel_path for m in mds], ["README.md"])


if __name__ == "__main__":
    unittest.main()
