"""Tests de l'écriture ciblée de config.toml (mêmes cas que tui/src/config/mod.rs, sans gi)."""

import os
from pathlib import Path
import stat
import tempfile
import tomllib
import unittest

from sidetty.config import edit as config_edit

REPO_ROOT = Path(__file__).resolve().parents[2]
CONFIG_FIXTURES = REPO_ROOT / "tests" / "fixtures" / "config"


class ConfigWriterTest(unittest.TestCase):
    def test_shared_fixtures_and_idempotence(self):
        cases_data = tomllib.loads((CONFIG_FIXTURES / "cases.toml").read_text(encoding="utf-8"))
        cases = cases_data["case"]
        self.assertGreaterEqual(len(cases), 10)

        for case in cases:
            name = case["name"]
            values = [(pair[0], pair[1]) for pair in case.get("values", [])]
            values.extend((key, None) for key in case.get("remove", []))
            with self.subTest(case=name), tempfile.TemporaryDirectory() as tmp:
                target = Path(tmp) / "nested" / "config.toml"
                original = None
                if not case.get("missing", False):
                    original = (CONFIG_FIXTURES / case["input"]).read_text(encoding="utf-8")
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_text(original, encoding="utf-8")

                if case.get("expect_error", False):
                    with self.assertRaises(ValueError):
                        config_edit.set_config_values(target, values)
                    if original is not None:
                        self.assertEqual(target.read_text(encoding="utf-8"), original)
                else:
                    config_edit.set_config_values(target, values)
                    expected = (CONFIG_FIXTURES / case["expected"]).read_text(encoding="utf-8")
                    self.assertEqual(target.read_text(encoding="utf-8"), expected)

                    # Idempotence : appliquer deux fois ne change plus rien.
                    config_edit.set_config_values(target, values)
                    self.assertEqual(target.read_text(encoding="utf-8"), expected)

    def test_preserves_symlink_and_file_mode(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            # Création : mode 0644.
            fresh = root / "sub" / "config.toml"
            config_edit.set_config_values(fresh, [("language", '"en"')])
            self.assertEqual(stat.S_IMODE(fresh.stat().st_mode), 0o644)

            # Lien symbolique + mode 0600 : la cible est mise à jour, le lien et le mode restent.
            real_file = root / "dotfiles-config.toml"
            real_file.write_text("scrollback = 2000\n", encoding="utf-8")
            os.chmod(real_file, 0o600)
            link = root / "config.toml"
            link.symlink_to(real_file)

            config_edit.set_config_values(link, [("language", '"fr"'), ("agents", "false")])
            self.assertTrue(link.is_symlink())
            self.assertEqual(stat.S_IMODE(real_file.stat().st_mode), 0o600)
            self.assertEqual(
                real_file.read_text(encoding="utf-8"),
                'scrollback = 2000\nlanguage = "fr"\nagents = false\n',
            )

    def test_quoted_keys_and_multiline_string_comments(self):
        # Clé racine citée valide en TOML : remplacée sans doublon.
        src = '"theme" = "dark"\n'
        self.assertEqual(config_edit.update_config_text(src, [("theme", '"light"')]), 'theme = "light"\n')

        # Chaîne multiligne contenant `#` avant `"""` + commentaire après `"""`.
        ml = 'editor = """\nfoo # pas un commentaire\nbar # non plus""" # garder\n'
        self.assertEqual(
            config_edit.update_config_text(ml, [("editor", '"hx"')]),
            'editor = "hx" # garder\n',
        )
        # Chaîne multiligne sans commentaire final mais avec `#` sur sa dernière ligne.
        ml2 = 'editor = """\nfoo # dans la chaine"""\n'
        self.assertEqual(
            config_edit.update_config_text(ml2, [("editor", '"hx"')]),
            'editor = "hx"\n',
        )


if __name__ == "__main__":
    unittest.main()
