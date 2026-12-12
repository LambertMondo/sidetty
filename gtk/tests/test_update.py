"""Tests de la vérification des mises à jour (sans gi ni réseau), comme la version terminal."""

import os
import tempfile
import unittest
from pathlib import Path

from sidetty.launch import update


class VersionTest(unittest.TestCase):
    def test_versions(self):
        self.assertEqual(update.parse_version("v0.5.0"), (0, 5, 0))
        self.assertEqual(update.parse_version("1.2"), (1, 2, 0))
        self.assertIsNone(update.parse_version("v0.6.0-rc1"))
        self.assertIsNone(update.parse_version("main"))
        self.assertIsNone(update.parse_version(None))
        self.assertTrue(update.is_newer("v0.10.0", "0.9.3"))
        self.assertTrue(update.is_newer("0.5.1", "0.5.0"))
        self.assertFalse(update.is_newer("0.5.0", "0.5.0"))
        self.assertFalse(update.is_newer("0.4.9", "0.5.0"))
        self.assertFalse(update.is_newer("garbage", "0.5.0"))

    def test_release_json(self):
        url = "https://github.com/LambertMondo/sidetty/releases/tag/v0.6.0"
        self.assertEqual(
            update.parse_release(f'{{"tag_name":"v0.6.0","html_url":"{url}","draft":false,"prerelease":false}}'),
            ("0.6.0", url),
        )
        self.assertIsNone(update.parse_release('{"tag_name":"v0.7.0","prerelease":true}'))
        self.assertIsNone(update.parse_release('{"message":"Not Found"}'))
        self.assertEqual(update.parse_release('{"tag_name":"0.6.1","html_url":"javascript:x"}'), ("0.6.1", update.release_url("0.6.1")))


class CacheTest(unittest.TestCase):
    def test_cache(self):
        cache = {}
        self.assertTrue(update.due(cache, 1_000_000))
        update.record(cache, ("0.6.0", update.release_url("0.6.0")), 1_000_000)
        self.assertFalse(update.due(cache, 1_000_000 + 3600))
        self.assertTrue(update.due(cache, 1_000_000 + update.CHECK_INTERVAL))
        self.assertTrue(update.due(cache, 999_000))
        self.assertEqual(update.pending(cache, "0.5.0")[0], "0.6.0")
        self.assertIsNone(update.pending(cache, "0.6.0"))
        cache["skipped"] = "0.6.0"
        self.assertIsNone(update.pending(cache, "0.5.0"))
        update.record(cache, None, 2_000_000)
        self.assertEqual(cache["latest"], "0.6.0")
        self.assertEqual(cache["checked_at"], 2_000_000)
        with tempfile.TemporaryDirectory() as tmp:
            path = update.cache_path(tmp)
            update.save_cache(path, cache)
            self.assertEqual(update.load_cache(path), cache)
            self.assertEqual(update.load_cache(Path(tmp) / "absent.json"), {})

    def test_cache_written_by_the_terminal_flavour(self):
        # Même fichier que la version terminal (serde) : champs absents tolérés.
        cache = {"checked_at": 1_000_000, "latest": "0.6.0"}
        self.assertEqual(update.pending(cache, "0.5.0"), ("0.6.0", update.release_url("0.6.0")))


class InstallCommandTest(unittest.TestCase):
    def test_git_checkout(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "my sidetty"
            package = root / "gtk" / "sidetty"
            package.mkdir(parents=True)
            self.assertIsNone(update.install_command(package))
            (root / ".git").mkdir()
            (root / "gtk" / "install.sh").write_text("#!/bin/sh\n")
            real = os.path.realpath(root)
            self.assertEqual(update.install_command(package), f"cd '{real}' && git pull --ff-only && ./gtk/install.sh")

    def test_release_archive(self):
        # Installée par install-gtk.sh : on relance l'installeur, qui prend la dernière version.
        # La version en cours est nommée : l'installeur garde ses fichiers.
        installer = "curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | SIDETTY_RUNNING_VERSION={} sh"
        with tempfile.TemporaryDirectory() as tmp:
            data_home = Path(tmp) / "data"
            package = data_home / "sidetty" / "desktop" / "v0.6.0" / "sidetty"
            package.mkdir(parents=True)
            self.assertEqual(update.install_command(package, data_home=str(data_home), home=tmp), installer.format("v0.6.0"))
            # Sans XDG_DATA_HOME (ou relatif, donc ignoré) : ~/.local/share.
            default = Path(tmp) / ".local" / "share" / "sidetty" / "desktop" / "v0.6.1" / "sidetty"
            default.mkdir(parents=True)
            self.assertEqual(update.install_command(default, data_home="", home=tmp), installer.format("v0.6.1"))
            self.assertEqual(update.install_command(default, data_home="data", home=tmp), installer.format("v0.6.1"))
            self.assertIsNone(update.install_command(package, data_home="", home=tmp))
            # Archive extraite à la main ailleurs, ou paquet installé par pip : notes seulement.
            elsewhere = Path(tmp) / "Downloads" / "sidetty-gtk-v0.6.0" / "sidetty"
            elsewhere.mkdir(parents=True)
            self.assertIsNone(update.install_command(elsewhere, data_home=str(data_home), home=tmp))


if __name__ == "__main__":
    unittest.main()
