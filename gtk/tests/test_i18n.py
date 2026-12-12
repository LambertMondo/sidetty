"""Tests d'internationalisation et de complétude du catalogue (sans gi)."""

import ast
import re
import tomllib
import unittest
from pathlib import Path

from sidetty import i18n

REPO_ROOT = Path(__file__).resolve().parents[2]
I18N_DIR = REPO_ROOT / "i18n"
GTK_SRC_DIR = REPO_ROOT / "gtk" / "sidetty"
TUI_SRC_DIR = REPO_ROOT / "tui" / "src"

PLACEHOLDER_RE = re.compile(r"\{([^{}]+)\}")
FRENCH_ACCENTS_RE = re.compile(r"[àâäæçéèêëîïôöœùûüÿÀÂÄÆÇÉÈÊËÎÏÔÖŒÙÛÜŸ]")


def _extract_python_keys():
    """Extrait les clés utilisées dans gtk/sidetty (sous-paquets compris) via ast."""
    keys = set()
    invalid = []

    for path in sorted(GTK_SRC_DIR.rglob("*.py")):
        if path.name == "i18n.py":
            continue
        source = path.read_text(encoding="utf-8")
        tree = ast.parse(source, filename=str(path))
        for node in ast.walk(tree):
            if not isinstance(node, ast.Call):
                continue
            func = node.func
            if isinstance(func, ast.Name):
                name = func.id
            elif isinstance(func, ast.Attribute):
                name = func.attr
            else:
                continue
            if name not in ("tr", "tr_n", "N_"):
                continue

            loc = f"{path.relative_to(REPO_ROOT)}:{node.lineno}"
            if name == "tr":
                if not node.args:
                    invalid.append(f"{loc}: tr() sans argument")
                    continue
                arg = node.args[0]
                if isinstance(arg, ast.Constant) and isinstance(arg.value, str):
                    keys.add(arg.value)
                elif isinstance(arg, ast.Name):
                    # Autorisé uniquement pour une variable déjà marquée par N_.
                    continue
                else:
                    invalid.append(f"{loc}: premier argument de tr() non littéral")
            elif name == "N_":
                if len(node.args) != 1 or not (isinstance(node.args[0], ast.Constant) and isinstance(node.args[0].value, str)):
                    invalid.append(f"{loc}: argument de N_() non littéral")
                else:
                    keys.add(node.args[0].value)
            elif name == "tr_n":
                if len(node.args) < 2:
                    invalid.append(f"{loc}: tr_n() avec moins de deux arguments")
                    continue
                for idx in (0, 1):
                    arg = node.args[idx]
                    if isinstance(arg, ast.Constant) and isinstance(arg.value, str):
                        keys.add(arg.value)
                    else:
                        invalid.append(f"{loc}: argument {idx + 1} de tr_n() non littéral")

    return keys, invalid


def _skip_rust_ws_and_comments(src, pos):
    n = len(src)
    while pos < n:
        c = src[pos]
        if c in " \t\r\n":
            pos += 1
        elif src.startswith("//", pos):
            nl = src.find("\n", pos)
            pos = n if nl == -1 else nl + 1
        elif src.startswith("/*", pos):
            depth = 1
            pos += 2
            while pos < n and depth > 0:
                if src.startswith("/*", pos):
                    depth += 1
                    pos += 2
                elif src.startswith("*/", pos):
                    depth -= 1
                    pos += 2
                else:
                    pos += 1
        else:
            break
    return pos


def _parse_rust_string(src, pos):
    """Analyse une chaîne littérale Rust classique à partir du guillemet ouvrant."""
    assert src[pos] == '"'
    pos += 1
    out = []
    n = len(src)
    while pos < n:
        c = src[pos]
        if c == '"':
            return "".join(out), pos + 1
        if c == "\\":
            pos += 1
            if pos >= n:
                raise ValueError("échappement incomplet")
            esc = src[pos]
            if esc == '"':
                out.append('"')
                pos += 1
            elif esc == "\\":
                out.append("\\")
                pos += 1
            elif esc == "n":
                out.append("\n")
                pos += 1
            elif esc == "r":
                out.append("\r")
                pos += 1
            elif esc == "t":
                out.append("\t")
                pos += 1
            elif esc == "0":
                out.append("\0")
                pos += 1
            elif esc == "'":
                out.append("'")
                pos += 1
            elif esc == "x":
                out.append(chr(int(src[pos + 1 : pos + 3], 16)))
                pos += 3
            elif esc == "u" and pos + 1 < n and src[pos + 1] == "{":
                end = src.index("}", pos + 2)
                code = src[pos + 2 : end].replace("_", "")
                out.append(chr(int(code, 16)))
                pos = end + 1
            elif esc in "\r\n":
                # Continuation de ligne Rust : ignore le saut de ligne et les espaces suivants.
                while pos < n and src[pos] in " \t\r\n":
                    pos += 1
            else:
                raise ValueError(f"échappement Rust inconnu : \\{esc}")
        else:
            out.append(c)
            pos += 1
    raise ValueError("chaîne Rust non fermée")


def _skip_rust_non_code(src, pos):
    """Avance au-delà d'un commentaire, d'une chaîne ou d'un caractère littéral Rust."""
    n = len(src)
    if src.startswith("//", pos):
        nl = src.find("\n", pos)
        return n if nl == -1 else nl + 1
    if src.startswith("/*", pos):
        depth = 1
        pos += 2
        while pos < n and depth > 0:
            if src.startswith("/*", pos):
                depth += 1
                pos += 2
            elif src.startswith("*/", pos):
                depth -= 1
                pos += 2
            else:
                pos += 1
        return pos
    # Chaîne brute r"..." ou r#"..."# (ou br"...")
    m = re.match(r'b?r(#*)"', src[pos:])
    if m:
        hashes = m.group(1)
        pos += len(m.group(0))
        closing = '"' + hashes
        end = src.find(closing, pos)
        return n if end == -1 else end + len(closing)
    # Chaîne standard "..." ou b"..."
    if src[pos] == '"' or src.startswith('b"', pos):
        if src[pos] == "b":
            pos += 1
        _, end = _parse_rust_string(src, pos)
        return end
    # Caractère littéral '...' (sans confondre avec une durée de vie 'a / 'static)
    if src[pos] == "'":
        if pos + 2 < n and src[pos + 1] == "\\":
            end = src.find("'", pos + 2)
            if end != -1 and end - pos <= 12:
                return end + 1
        elif pos + 2 < n and src[pos + 2] == "'":
            return pos + 3
    return pos + 1


def _extract_rust_keys():
    """Extrait les clés utilisées dans tui/src (dossiers compris)."""
    keys = set()
    invalid = []
    call_re = re.compile(r"(tr_n|trf|tr|n_)\s*\(")
    ident_re = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")

    for path in sorted(TUI_SRC_DIR.rglob("*.rs")):
        if path.name == "i18n.rs":
            continue
        src = path.read_text(encoding="utf-8")
        n = len(src)
        pos = 0
        while pos < n:
            # Saute commentaires et littéraux hors appel.
            if src.startswith(("//", "/*", '"', 'b"'), pos) or (src[pos] in "rb" and re.match(r'b?r(#*)"', src[pos:])):
                pos = _skip_rust_non_code(src, pos)
                continue
            if src[pos] == "'":
                pos = _skip_rust_non_code(src, pos)
                continue

            m = call_re.match(src, pos)
            if m and (pos == 0 or not (src[pos - 1].isalnum() or src[pos - 1] == "_")):
                func = m.group(1)
                lineno = src.count("\n", 0, pos) + 1
                loc = f"{path.relative_to(REPO_ROOT)}:{lineno}"
                arg_pos = _skip_rust_ws_and_comments(src, m.end())
                if func == "tr_n":
                    if arg_pos < n and src[arg_pos] == '"':
                        one, arg_pos = _parse_rust_string(src, arg_pos)
                        arg_pos = _skip_rust_ws_and_comments(src, arg_pos)
                        if arg_pos < n and src[arg_pos] == ",":
                            arg_pos = _skip_rust_ws_and_comments(src, arg_pos + 1)
                            if arg_pos < n and src[arg_pos] == '"':
                                other, arg_pos = _parse_rust_string(src, arg_pos)
                                keys.add(one)
                                keys.add(other)
                                pos = arg_pos
                                continue
                    invalid.append(f"{loc}: arguments non littéraux dans tr_n()")
                    pos = m.end()
                    continue

                if arg_pos < n and src[arg_pos] == '"':
                    val, arg_pos = _parse_rust_string(src, arg_pos)
                    keys.add(val)
                    pos = arg_pos
                    continue

                if func == "tr":
                    im = ident_re.match(src, arg_pos)
                    if im:
                        after = _skip_rust_ws_and_comments(src, im.end())
                        if after < n and src[after] == ")":
                            pos = after + 1
                            continue

                invalid.append(f"{loc}: premier argument non littéral dans {func}()")
                pos = m.end()
                continue

            pos += 1

    return keys, invalid


class I18nApiTest(unittest.TestCase):
    def setUp(self):
        self._saved_lang = i18n._lang

    def tearDown(self):
        i18n._lang = self._saved_lang

    def test_detect(self):
        self.assertEqual(i18n.detect("fr", {}), "fr")
        self.assertEqual(i18n.detect("en", {}), "en")
        self.assertEqual(i18n.detect("FR", {"LANG": "en_US.UTF-8"}), "fr")
        self.assertEqual(i18n.detect("EN", {"LANG": "fr_FR.UTF-8"}), "en")
        self.assertEqual(i18n.detect(None, {}), "en")
        self.assertEqual(i18n.detect("auto", {}), "en")

        self.assertEqual(i18n.detect("auto", {"LANGUAGE": "fr_FR:en_US", "LANG": "en_US.UTF-8"}), "fr")
        self.assertEqual(i18n.detect("auto", {"LANGUAGE": "en:fr", "LANG": "fr_FR.UTF-8"}), "en")
        self.assertEqual(i18n.detect("auto", {"LANGUAGE": "", "LANG": "fr_FR.UTF-8"}), "fr")

        self.assertEqual(i18n.detect(None, {"LC_ALL": "C", "LANG": "fr_FR.UTF-8"}), "en")
        self.assertEqual(i18n.detect(None, {"LC_ALL": "POSIX", "LANG": "fr_FR.UTF-8"}), "en")
        self.assertEqual(i18n.detect(None, {"LC_ALL": "", "LC_MESSAGES": "fr_CH.UTF-8", "LANG": "en_US.UTF-8"}), "fr")
        self.assertEqual(i18n.detect(None, {"LANG": "fr_CA.UTF-8@euro"}), "fr")
        self.assertEqual(i18n.detect("de", {"LANG": "fr_FR.UTF-8"}), "fr")
        self.assertEqual(i18n.detect("de", {"LANG": "en_US.UTF-8"}), "en")

    def test_tr_and_tr_n(self):
        i18n.init("fr")
        self.assertEqual(i18n.tr("Lecture du dépôt…"), "Lecture du dépôt…")
        self.assertEqual(i18n.tr("clé absente"), "clé absente")
        self.assertEqual(i18n.tr_n("{n} fichier modifié", "{n} fichiers modifiés", 0), "0 fichier modifié")
        self.assertEqual(i18n.tr_n("{n} fichier modifié", "{n} fichiers modifiés", 1), "1 fichier modifié")
        self.assertEqual(i18n.tr_n("{n} fichier modifié", "{n} fichiers modifiés", 2), "2 fichiers modifiés")

        i18n.init("en")
        self.assertEqual(i18n.tr("Lecture du dépôt…"), "Reading repository…")
        self.assertEqual(i18n.tr("clé absente"), "clé absente")
        self.assertEqual(i18n.tr_n("{n} fichier modifié", "{n} fichiers modifiés", 0), "0 changed files")
        self.assertEqual(i18n.tr_n("{n} fichier modifié", "{n} fichiers modifiés", 1), "1 changed file")
        self.assertEqual(i18n.tr_n("{n} fichier modifié", "{n} fichiers modifiés", 2), "2 changed files")
        # Valeurs avec accolades non réinterprétées.
        self.assertEqual(i18n.tr("A {x} B {y}", x="{y}", y="ok"), "A {y} B ok")

    def test_commit_prompts(self):
        for lang, expected_end in (("fr", "Derniers commits du dépôt :\n"), ("en", "Recent commits in this repository:\n")):
            path = I18N_DIR / f"commit_prompt.{lang}.txt"
            self.assertTrue(path.is_file(), f"fichier manquant : {path}")
            content = path.read_text(encoding="utf-8")
            self.assertTrue(content.strip(), f"fichier vide : {path}")
            self.assertTrue(content.endswith("\n"), f"saut de ligne final manquant : {path}")
            i18n.init(lang)
            self.assertEqual(i18n.commit_prompt(), content)
            self.assertTrue(i18n.commit_prompt().endswith(expected_end))


class CatalogCompletenessTest(unittest.TestCase):
    def test_catalog_matches_sources(self):
        py_keys, py_invalid = _extract_python_keys()
        rs_keys, rs_invalid = _extract_rust_keys()

        self.assertEqual(py_invalid, [], "Appels invalides côté GTK :\n" + "\n".join(py_invalid))
        self.assertEqual(rs_invalid, [], "Appels invalides côté TUI :\n" + "\n".join(rs_invalid))

        used = py_keys | rs_keys
        self.assertGreater(len(py_keys), 50)
        self.assertGreater(len(rs_keys), 50)

        catalog_path = I18N_DIR / "en.toml"
        data = tomllib.loads(catalog_path.read_text(encoding="utf-8"))
        for k, v in data.items():
            self.assertIsInstance(v, str, f"valeur non textuelle pour {k!r}")

        catalog_keys = set(data.keys())
        missing = sorted(used - catalog_keys)
        unused = sorted(catalog_keys - used)

        self.assertEqual(missing, [], f"{len(missing)} clés manquantes dans i18n/en.toml :\n" + "\n".join(repr(k) for k in missing))
        self.assertEqual(unused, [], f"{len(unused)} clés inutilisées dans i18n/en.toml :\n" + "\n".join(repr(k) for k in unused))

        for k, v in data.items():
            self.assertEqual(
                set(PLACEHOLDER_RE.findall(k)),
                set(PLACEHOLDER_RE.findall(v)),
                f"placeholders différents pour {k!r} → {v!r}",
            )
            self.assertIsNone(
                FRENCH_ACCENTS_RE.search(v),
                f"accent français dans la traduction anglaise de {k!r} → {v!r}",
            )


if __name__ == "__main__":
    unittest.main()
