"""Tests du suivi de fin des commandes longues et du formatage des durées (sans gi)."""

import unittest

from sidetty import i18n
from sidetty.terminal.command_watch import ACTIVITY_QUIET_SECONDS, LONG_COMMAND_SECS, CommandWatch, busy_burst_ended, format_duration


class CommandWatchTest(unittest.TestCase):
    def test_constant(self):
        self.assertEqual(LONG_COMMAND_SECS, 10)

    def test_busy_burst_ends_after_quiet_period(self):
        self.assertIsNone(busy_burst_ended(None, 30.0, 40.0))
        # Toujours en train d'écrire (silence plus court que le délai de repos).
        self.assertIsNone(busy_burst_ended(0.0, 30.0, 31.0))
        # Silence : la série a duré du premier au dernier octet écrit.
        self.assertEqual(busy_burst_ended(0.0, 30.0, 30.0 + ACTIVITY_QUIET_SECONDS + 1), 30.0)

    def test_idle_stays_silent(self):
        watch = CommandWatch()
        self.assertIsNone(watch.update(None, 0.0))
        self.assertIsNone(watch.update(None, 25.0))

    def test_short_command_is_ignored(self):
        watch = CommandWatch()
        self.assertIsNone(watch.update("ls", 10.0))
        self.assertIsNone(watch.update(None, 19.9))

    def test_long_command_notifies_with_initial_name(self):
        watch = CommandWatch()
        self.assertIsNone(watch.update("pytest", 100.0))
        self.assertEqual(watch.update(None, 110.0), ("pytest", 10))
        self.assertIsNone(watch.update(None, 140.0))

    def test_rename_during_command_keeps_initial_name_and_start(self):
        watch = CommandWatch()
        self.assertIsNone(watch.update("cargo", 50.0))
        self.assertIsNone(watch.update("rustc", 58.0))
        self.assertIsNone(watch.update("ld", 64.0))
        self.assertEqual(watch.update(None, 65.4), ("cargo", 15))


class FormatDurationTest(unittest.TestCase):
    def setUp(self):
        self._saved_lang = i18n._lang

    def tearDown(self):
        i18n._lang = self._saved_lang

    def test_examples_fr_and_en(self):
        for lang in ("fr", "en"):
            i18n.init(lang)
            self.assertEqual(format_duration(0), "0 s")
            self.assertEqual(format_duration(9), "9 s")
            self.assertEqual(format_duration(59), "59 s")
            self.assertEqual(format_duration(60), "1 min 0 s")
            self.assertEqual(format_duration(75), "1 min 15 s")
            self.assertEqual(format_duration(3599), "59 min 59 s")
            self.assertEqual(format_duration(3600), "1 h 0 min")
            self.assertEqual(format_duration(3725), "1 h 2 min")


if __name__ == "__main__":
    unittest.main()
