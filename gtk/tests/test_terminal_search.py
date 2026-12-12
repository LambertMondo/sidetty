"""Tests unitaires de la logique pure de recherche et défilement des terminaux (sans gi)."""

import unittest

from sidetty.terminal import history as tl


class TerminalSearchLogicTest(unittest.TestCase):
    def test_smart_case(self):
        self.assertFalse(tl.is_case_sensitive(""))
        self.assertFalse(tl.is_case_sensitive("bonjour"))
        self.assertFalse(tl.is_case_sensitive("a.b[0]+? 123"))
        self.assertFalse(tl.is_case_sensitive("été"))
        self.assertTrue(tl.is_case_sensitive("Bonjour"))
        self.assertTrue(tl.is_case_sensitive("fooBar"))
        self.assertTrue(tl.is_case_sensitive("Été"))

    def test_search_flags(self):
        base = tl.PCRE2_UTF | tl.PCRE2_UCP | tl.PCRE2_MULTILINE
        self.assertEqual(tl.search_flags("hello"), base | tl.PCRE2_CASELESS)
        self.assertEqual(tl.search_flags("été 42"), base | tl.PCRE2_CASELESS)
        self.assertEqual(tl.search_flags("Hello"), base)
        self.assertEqual(tl.search_flags("Été"), base)
        self.assertEqual(tl.search_flags("a[0]"), base | tl.PCRE2_CASELESS)


class TerminalScrollLogicTest(unittest.TestCase):
    def test_scroll_offset_lines(self):
        self.assertEqual(tl.scroll_offset_lines(100.0, 24.0, 76.0), 0)
        self.assertEqual(tl.scroll_offset_lines(100.0, 24.0, 75.0), 1)
        self.assertEqual(tl.scroll_offset_lines(100.0, 24.0, 34.0), 42)
        self.assertEqual(tl.scroll_offset_lines(100.0, 24.0, 75.4), 1)
        self.assertEqual(tl.scroll_offset_lines(100.0, 24.0, 75.6), 0)
        self.assertEqual(tl.scroll_offset_lines(10.0, 24.0, 0.0), 0)
        self.assertEqual(tl.scroll_offset_lines(0.0, 0.0, 0.0), 0)

    def test_page_scroll_target(self):
        # Remonter d'une page, borné à lower.
        self.assertEqual(tl.page_scroll_target(0.0, 100.0, 24.0, 76.0, -1), 52.0)
        self.assertEqual(tl.page_scroll_target(0.0, 100.0, 24.0, 10.0, -1), 0.0)
        # Descendre d'une page, borné à upper - page_size.
        self.assertEqual(tl.page_scroll_target(0.0, 100.0, 24.0, 20.0, 1), 44.0)
        self.assertEqual(tl.page_scroll_target(0.0, 100.0, 24.0, 60.0, 1), 76.0)
        # Ajustement plus petit que la page : reste à lower.
        self.assertEqual(tl.page_scroll_target(0.0, 10.0, 24.0, 0.0, 1), 0.0)


class ForegroundProcessLogicTest(unittest.TestCase):
    def test_resolve_foreground_detects_exec_editor(self):
        shells = tl.shell_comm_names("/bin/bash")
        self.assertIsNone(tl.resolve_foreground_process(100, 100, "bash\n", shells))
        self.assertEqual(tl.resolve_foreground_process(100, 100, "hx\n", shells), "hx")
        self.assertEqual(tl.resolve_foreground_process(100, 100, "python3\n", shells), "python3")
        self.assertEqual(tl.resolve_foreground_process(200, 100, "bash\n", shells), "bash")
        self.assertEqual(tl.resolve_foreground_process(200, 100, None, shells), "?")
        self.assertIsNone(tl.resolve_foreground_process(0, 100, "hx", shells))


if __name__ == "__main__":
    unittest.main()
