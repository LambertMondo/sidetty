"""Tests de la logique de l'assistant de premier lancement (sans gi)."""

import json
from pathlib import Path
import tempfile
import unittest

from sidetty import agents, i18n
from sidetty.config import first_run, themes


class SetupStateTest(unittest.TestCase):
    def setUp(self):
        self._saved_lang = i18n._lang
        self.all_themes = themes.load()

    def tearDown(self):
        i18n._lang = self._saved_lang

    def _make_state(
        self,
        *,
        first_run_mode=True,
        items=None,
        lang_setting="fr",
        original_lang="fr",
        system_lang="fr",
        current_editor=None,
        editor_choices=None,
        auto_editor="nvim",
        distro="ubuntu",
    ):
        choices = (
            editor_choices
            if editor_choices is not None
            else first_run.collect_editor_choices(lambda p: p in ("nvim", "nano"))
        )
        return first_run.SetupState(
            first_run=first_run_mode,
            current_lang_setting=lang_setting,
            original_lang=original_lang,
            system_lang=system_lang,
            current_theme_id="nord",
            current_agents=True,
            themes_dict=self.all_themes,
            instruction_items=items or [],
            current_editor=current_editor,
            editor_choices=choices,
            auto_editor=auto_editor,
            distro=distro,
        )

    def test_should_run_setup(self):
        self.assertTrue(first_run.should_run_setup(False, {}))
        self.assertTrue(first_run.should_run_setup(False, {"SIDETTY_NO_SETUP": ""}))
        self.assertFalse(first_run.should_run_setup(True, {}))
        self.assertFalse(first_run.should_run_setup(False, {"SIDETTY_NO_SETUP": "1"}))
        self.assertFalse(first_run.should_run_setup(True, {"SIDETTY_NO_SETUP": "1"}))

    def test_initial_language_first_run_vs_relaunch(self):
        first = self._make_state(first_run_mode=True, lang_setting="fr", original_lang="fr", system_lang="fr")
        self.assertEqual(first.language_choice, "en")
        self.assertEqual(first.preview_lang(), "en")

        relaunch = self._make_state(first_run_mode=False, lang_setting="fr", original_lang="fr", system_lang="en")
        self.assertEqual(relaunch.language_choice, "fr")
        self.assertEqual(relaunch.preview_lang(), "fr")

        relaunch_auto = self._make_state(first_run_mode=False, lang_setting=None, original_lang="fr", system_lang="fr")
        self.assertEqual(relaunch_auto.language_choice, "auto")
        self.assertEqual(relaunch_auto.preview_lang(), "fr")

    def test_step_progression_and_back_noop_on_first_step(self):
        s = self._make_state()
        self.assertEqual(s.step, first_run.Step.LANGUAGE)
        self.assertEqual(s.step.dots(), "● ○ ○ ○ ○ ○")
        self.assertFalse(s.back())
        self.assertEqual(s.step, first_run.Step.LANGUAGE)

        expected = [
            (first_run.Step.THEME, "● ● ○ ○ ○ ○"),
            (first_run.Step.AGENTS, "● ● ● ○ ○ ○"),
            (first_run.Step.EDITOR, "● ● ● ● ○ ○"),
            (first_run.Step.OPENING, "● ● ● ● ● ○"),
            (first_run.Step.READY, "● ● ● ● ● ●"),
        ]
        for step, dots in expected:
            self.assertIsNone(s.next())
            self.assertEqual(s.step, step)
            self.assertEqual(s.step.dots(), dots)

        self.assertTrue(s.back())
        self.assertEqual(s.step, first_run.Step.OPENING)
        self.assertTrue(s.back())
        self.assertEqual(s.step, first_run.Step.EDITOR)
        self.assertTrue(s.back())
        self.assertEqual(s.step, first_run.Step.AGENTS)
        self.assertIsNone(s.next())  # Éditeur
        self.assertIsNone(s.next())  # Clic sur un fichier
        self.assertFalse(s.open_in_editor)  # aperçu par défaut
        s.open_in_editor = True
        self.assertIsNone(s.next())  # Prêt
        outcome = s.next()
        self.assertIsNotNone(outcome)
        self.assertEqual(outcome.language_toml, '"en"')
        self.assertIsNone(outcome.editor)
        self.assertTrue(outcome.open_in_editor)

    def test_editor_choices_order_and_helix_detection(self):
        empty = first_run.collect_editor_choices(lambda _p: False)
        self.assertEqual([c.command for c in empty], [None, "hx"])
        self.assertFalse(empty[1].installed)

        arch = first_run.collect_editor_choices(lambda p: p in ("helix", "nano", "nvim", "micro"))
        self.assertEqual([c.command for c in arch], [None, "nano", "helix", "nvim", "micro"])
        self.assertEqual(arch[1].kind, "nano")
        self.assertTrue(arch[1].installed)
        self.assertEqual(arch[2].kind, "helix")
        self.assertTrue(arch[2].installed)

        both = first_run.collect_editor_choices(lambda p: p in ("hx", "helix", "vim", "kak", "emacs"))
        self.assertEqual([c.command for c in both], [None, "hx", "vim", "kak", "emacs"])
        self.assertTrue(both[1].installed)

        # Guide de commandes adapté à l'éditeur sélectionné (y compris en mode Automatique).
        state = self._make_state(first_run_mode=False, editor_choices=arch, auto_editor="nano")
        self.assertIn("Ctrl+S", state.selected_editor_hint())
        state.select_editor(2)  # Helix
        self.assertIn(":wq", state.selected_editor_hint())

    def test_editor_preselection_and_config_writes(self):
        choices = first_run.collect_editor_choices(lambda p: p in ("helix", "nvim", "vim"))

        # Aucun réglage → Automatique.
        s = self._make_state(first_run_mode=False, current_editor=None, editor_choices=choices)
        self.assertEqual(s.editor_idx, 0)
        self.assertIsNone(s.finish().editor)

        # Réglage existant présent dans la liste → présélectionné.
        s_nvim = self._make_state(first_run_mode=False, current_editor=["nvim"], editor_choices=choices)
        self.assertEqual(s_nvim.editor_idx, 2)
        self.assertEqual(s_nvim.finish().editor, "nvim")

        # Helix trouvé sous le nom `helix` : `editor = "hx"` présélectionne Helix et écrit `helix`.
        s_hx = self._make_state(first_run_mode=False, current_editor=["hx"], editor_choices=choices)
        self.assertEqual(s_hx.editor_idx, 1)
        self.assertFalse(s_hx.helix_install_needed())
        self.assertEqual(s_hx.finish().editor, "helix")

        # Commande personnalisée ou éditeur absent → « Garder la valeur actuelle » présélectionné,
        # qui ne réécrit ni ne retire la clé.
        s_custom = self._make_state(first_run_mode=False, current_editor=["hx", "--vsplit"], editor_choices=choices)
        self.assertEqual((s_custom.editor_idx, s_custom.editor_choices[1].kind), (1, "current"))
        self.assertTrue(s_custom.finish().editor_keep)
        s_absent = self._make_state(first_run_mode=False, current_editor=["nano"], editor_choices=choices)
        self.assertEqual((s_absent.editor_idx, s_absent.editor_choices[1].command), (1, "nano"))
        with tempfile.TemporaryDirectory() as tmp:
            cfg = Path(tmp) / "config.toml"
            cfg.write_text('editor = ["hx", "{file}:{line}"]\n', encoding="utf-8")
            s_tpl = self._make_state(first_run_mode=False, current_editor=["hx", "{file}:{line}"], editor_choices=choices)
            self.assertEqual(first_run.apply_setup_outcome(s_tpl.finish(), cfg), [])
            self.assertIn('editor = ["hx", "{file}:{line}"]\n', cfg.read_text(encoding="utf-8"))

        # Helix absent : `helix_install_needed` vrai, écrit `hx` ; Automatique retire une clé existante
        # en préservant commentaires et tables [[commands]].
        no_hx = first_run.collect_editor_choices(lambda p: p == "vim")
        s_edit = self._make_state(first_run_mode=False, current_editor=["vim"], editor_choices=no_hx)
        self.assertEqual(s_edit.editor_idx, 2)
        self.assertFalse(s_edit.helix_install_needed())

        with tempfile.TemporaryDirectory() as tmp:
            cfg = Path(tmp) / "config.toml"
            cfg.write_text(
                '# Mes réglages\nscrollback = 5000\n\n[[commands]]\nname = "Docker"\nrun = "lazydocker"\n',
                encoding="utf-8",
            )

            # Choisit Helix (absent → "hx").
            s_edit.select_editor(1)
            self.assertTrue(s_edit.helix_install_needed())
            self.assertTrue(s_edit.finish().install_helix)
            self.assertEqual(first_run.apply_setup_outcome(s_edit.finish(), cfg), [])
            text = cfg.read_text(encoding="utf-8")
            self.assertIn('editor = "hx"\n', text)
            self.assertNotIn("path_links", text)  # aperçu : valeur par défaut, pas de clé
            self.assertIn("# Mes réglages\n", text)
            s_edit.open_in_editor = True
            self.assertEqual(first_run.apply_setup_outcome(s_edit.finish(), cfg), [])
            self.assertIn('path_links = "editor"\n', cfg.read_text(encoding="utf-8"))
            s_edit.open_in_editor = False
            self.assertIn('[[commands]]\nname = "Docker"\nrun = "lazydocker"\n', text)

            # Choisit Automatique → retire `editor` tout en gardant le reste.
            s_edit.select_editor(0)
            self.assertFalse(s_edit.helix_install_needed())
            self.assertFalse(s_edit.finish().install_helix)
            self.assertEqual(first_run.apply_setup_outcome(s_edit.finish(), cfg), [])
            text2 = cfg.read_text(encoding="utf-8")
            self.assertNotIn("editor =", text2)
            self.assertIn("# Mes réglages\n", text2)
            self.assertIn('[[commands]]\nname = "Docker"\nrun = "lazydocker"\n', text2)

    def test_cancel_restores_original_previews(self):
        s = self._make_state(first_run_mode=True, original_lang="fr", system_lang="fr")
        self.assertEqual(s.select_language("auto"), "fr")
        self.assertEqual(s.select_language("en"), "en")
        self.assertEqual(s.select_theme("dracula"), "dracula")

        cancel = s.cancel()
        self.assertEqual(cancel.restore_lang, "fr")
        self.assertEqual(cancel.restore_theme_id, "nord")

    def test_instruction_items_locked_and_apply_outcome(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            (home / ".claude").mkdir()
            (home / ".codex").mkdir()
            claude_md = home / ".claude" / "CLAUDE.md"
            codex_md = home / ".codex" / "AGENTS.md"
            claude_md.write_text("# Règles\n\n" + agents.INSTRUCTIONS_TEXT + "\n", encoding="utf-8")
            codex_md.write_text("# Instructions\n", encoding="utf-8")

            items = first_run.collect_instruction_items(home)
            self.assertEqual(len(items), 2)
            self.assertTrue(items[0].already_added)
            self.assertTrue(items[0].checked)
            self.assertFalse(items[1].already_added)
            self.assertFalse(items[1].checked)

            s = self._make_state(items=items)
            # Le fichier déjà ajouté ne peut pas être décoché.
            s.toggle_instruction(0, False)
            self.assertTrue(s.instruction_items[0].checked)

            # Cocher Codex et terminer.
            s.toggle_instruction(1, True)
            s.select_language("fr")
            s.select_theme("tokyo-night")
            outcome = s.finish()
            self.assertEqual(outcome.language_setting, "fr")
            self.assertEqual(outcome.language_toml, '"fr"')
            self.assertEqual(outcome.effective_lang, "fr")
            self.assertEqual(outcome.theme_id, "tokyo-night")
            self.assertTrue(outcome.agents_enabled)
            self.assertEqual(outcome.instruction_files_to_write, [codex_md])

            cfg = home / "config.toml"
            errors = first_run.apply_setup_outcome(outcome, cfg)
            self.assertEqual(errors, [])
            self.assertEqual(cfg.read_text(encoding="utf-8"), 'language = "fr"\nagents = true\n')
            self.assertIn(agents.INSTRUCTIONS_START, codex_md.read_text(encoding="utf-8"))

            # Désactiver le carré Agents n'écrit aucun fichier d'instructions.
            s.set_agents_enabled(False)
            outcome2 = s.finish()
            self.assertFalse(outcome2.agents_enabled)
            self.assertEqual(outcome2.instruction_files_to_write, [])

    def test_apply_outcome_continues_on_config_or_file_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = root / "config.toml"
            cfg.write_text("language = [\n", encoding="utf-8")
            good = root / "AGENTS.md"
            good.write_text("# OK\n", encoding="utf-8")

            outcome = first_run.SetupOutcome(
                language_setting="en",
                language_toml='"en"',
                effective_lang="en",
                theme_id="system",
                agents_enabled=True,
                instruction_files_to_write=[good],
            )
            errors = first_run.apply_setup_outcome(outcome, cfg)
            self.assertEqual(len(errors), 1)
            self.assertEqual(errors[0][0], "config.toml")
            # config.toml cassé reste intact, mais le fichier d'instructions a bien été écrit.
            self.assertEqual(cfg.read_text(encoding="utf-8"), "language = [\n")
            self.assertIn(agents.INSTRUCTIONS_START, good.read_text(encoding="utf-8"))

    def test_legacy_state_json_without_setup_done(self):
        legacy = json.loads('{"projects": ["/tmp/demo"], "terminal_theme": "nord"}')
        self.assertFalse(bool(legacy.get("setup_done", False)))
        legacy["setup_done"] = True
        reloaded = json.loads(json.dumps(legacy))
        self.assertTrue(reloaded.get("setup_done", False))


if __name__ == "__main__":
    unittest.main()
