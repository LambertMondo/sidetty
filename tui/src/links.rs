//! Repérage des liens (URL, chemins de fichiers, commits) dans une ligne de terminal,
//! résolution des chemins dans le projet et génération des étiquettes clavier.

use std::fs;
use std::path::{Path, PathBuf};

/// Une URL repérée dans une ligne : indices en caractères (`end` exclu) et texte exact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkSpan {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Nature d'un lien détecté dans une ligne de terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Url,
    Path,
    Commit,
}

/// Un lien repéré dans une ligne : indices en caractères (`end` exclu), cible normalisée
/// et ligne/colonne optionnelles pour un chemin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub kind: LinkKind,
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub line: Option<usize>,
    pub col: Option<usize>,
}

impl Link {
    /// Cible formatée pour la copie (inclut `:ligne` / `:ligne:colonne` pour un chemin).
    pub fn copy_text(&self) -> String {
        if self.kind == LinkKind::Path {
            match (self.line, self.col) {
                (Some(l), Some(c)) => format!("{}:{l}:{c}", self.text),
                (Some(l), None) => format!("{}:{l}", self.text),
                (None, _) => self.text.clone(),
            }
        } else {
            self.text.clone()
        }
    }
}

const SCHEMES: &[&str] = &["https://", "http://", "ftp://", "file://"];
pub const HINT_ALPHABET: &str = "asdfjklghqwertyuiopzxcvbnm";

fn match_scheme(chars: &[char]) -> Option<usize> {
    for &scheme in SCHEMES {
        let len = scheme.len();
        if chars.len() >= len
            && chars[..len]
                .iter()
                .zip(scheme.chars())
                .all(|(c, p)| c.eq_ignore_ascii_case(&p))
        {
            return Some(len);
        }
    }
    None
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_url_stop(c: char) -> bool {
    c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`')
}

fn is_trailing_punct(c: char) -> bool {
    matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}')
}

/// Repère toutes les URL (`http`, `https`, `ftp`, `file`) dans une ligne logique.
/// Les bornes `start`/`end` sont des indices de caractères (`end` exclu).
pub fn find_urls(line: &str) -> Vec<LinkSpan> {
    let chars: Vec<char> = line.chars().collect();
    let n = chars.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        if let Some(scheme_len) = match_scheme(&chars[i..]) {
            let prev_ok = i == 0 || !is_word_char(chars[i - 1]);
            if prev_ok {
                let body_start = i + scheme_len;
                let mut end = body_start;
                while end < n && !is_url_stop(chars[end]) {
                    end += 1;
                }
                let mut trimmed = end;
                while trimmed > body_start && is_trailing_punct(chars[trimmed - 1]) {
                    trimmed -= 1;
                }
                if trimmed > body_start {
                    let text: String = chars[i..trimmed].iter().collect();
                    out.push(LinkSpan { start: i, end: trimmed, text });
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

fn is_path_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | '+' | '@' | '~' | '/')
}

fn is_hex_lower(c: char) -> bool {
    matches!(c, '0'..='9' | 'a'..='f')
}

fn is_commit_blocker(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn overlaps_any(spans: &[Link], start: usize, end: usize) -> bool {
    spans.iter().any(|s| start < s.end && s.start < end)
}

fn has_name_dot_ext(comp: &[char]) -> bool {
    let Some(dot_pos) = comp.iter().rposition(|&c| c == '.') else {
        return false;
    };
    if dot_pos == 0 {
        return false;
    }
    let ext = &comp[dot_pos + 1..];
    (1..=10).contains(&ext.len()) && ext.iter().all(|c| c.is_ascii_alphanumeric())
}

fn parse_digits(chars: &[char], pos: usize) -> Option<(usize, Option<usize>)> {
    if pos >= chars.len() || chars[pos] != ':' {
        return None;
    }
    let mut end = pos + 1;
    while end < chars.len() && chars[end].is_ascii_digit() {
        end += 1;
    }
    if end == pos + 1 {
        return None;
    }
    let raw: String = chars[pos + 1..end].iter().collect();
    let val = raw.parse::<usize>().ok().filter(|&v| v > 0);
    Some((end, val))
}

/// Repère tous les liens (URL, chemins de fichiers et commits) dans une ligne logique.
/// Résultat trié par `start`, sans chevauchement (priorité : URL > chemin > commit).
pub fn find_links(line: &str) -> Vec<Link> {
    let chars: Vec<char> = line.chars().collect();
    let n = chars.len();
    let mut out: Vec<Link> = find_urls(line)
        .into_iter()
        .map(|s| Link { kind: LinkKind::Url, start: s.start, end: s.end, text: s.text, line: None, col: None })
        .collect();

    // 2. Chemins de fichiers.
    let mut i = 0;
    while i < n {
        if !is_path_char(chars[i]) {
            i += 1;
            continue;
        }
        let run_start = i;
        while i < n && is_path_char(chars[i]) {
            i += 1;
        }
        let run_end = i;
        let mut trimmed = run_end;
        while trimmed > run_start && matches!(chars[trimmed - 1], '.' | '-') {
            trimmed -= 1;
        }
        if trimmed == run_start {
            continue;
        }
        let cand = &chars[run_start..trimmed];
        if cand[0] == '-' || cand[cand.len() - 1] == '/' {
            continue;
        }
        if cand == ['.'] || cand == ['.', '.'] || cand == ['~'] || cand.iter().all(|&c| c == '/' || c == '.') {
            continue;
        }
        let last_slash = cand.iter().rposition(|&c| c == '/');
        let last_comp = match last_slash {
            Some(pos) => &cand[pos + 1..],
            None => cand,
        };
        if !last_comp.iter().any(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        if last_slash.is_none() && !has_name_dot_ext(last_comp) {
            continue;
        }
        let mut span_end = trimmed;
        let mut line_num = None;
        let mut col_num = None;
        if let Some((after_line, l)) = parse_digits(&chars, trimmed) {
            span_end = after_line;
            line_num = l;
            if let Some((after_col, c)) = parse_digits(&chars, after_line) {
                span_end = after_col;
                col_num = c;
            }
        }
        if !overlaps_any(&out, run_start, span_end) {
            let text: String = cand.iter().collect();
            out.push(Link { kind: LinkKind::Path, start: run_start, end: span_end, text, line: line_num, col: col_num });
        }
    }

    // 3. Identifiants de commit.
    let mut j = 0;
    while j < n {
        if !is_hex_lower(chars[j]) {
            j += 1;
            continue;
        }
        let start = j;
        while j < n && is_hex_lower(chars[j]) {
            j += 1;
        }
        let end = j;
        let len = end - start;
        if !(7..=40).contains(&len) {
            continue;
        }
        let prev_ok = start == 0 || !is_commit_blocker(chars[start - 1]);
        let next_ok = end == n || !is_commit_blocker(chars[end]);
        if !prev_ok || !next_ok {
            continue;
        }
        let slice = &chars[start..end];
        let has_digit = slice.iter().any(|c| c.is_ascii_digit());
        let has_letter = slice.iter().any(|c| matches!(c, 'a'..='f'));
        if has_digit && has_letter && !overlaps_any(&out, start, end) {
            let text: String = slice.iter().collect();
            out.push(Link { kind: LinkKind::Commit, start, end, text, line: None, col: None });
        }
    }

    out.sort_by_key(|l| l.start);
    out
}

/// Résout `text` en un fichier ordinaire à l'intérieur de `project_root`.
/// Renvoie `(chemin absolu canonique, chemin relatif au projet avec '/')`.
pub fn resolve_path(text: &str, cwd: &Path, project_root: &Path) -> Option<(PathBuf, String)> {
    resolve_path_with_home(text, cwd, project_root, &crate::util::home_dir())
}

fn resolve_path_with_home(text: &str, cwd: &Path, project_root: &Path, home: &Path) -> Option<(PathBuf, String)> {
    let root_canon = fs::canonicalize(project_root).ok()?;
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(rest) = text.strip_prefix("~/") {
        candidates.push(home.join(rest));
    } else if Path::new(text).is_absolute() {
        candidates.push(PathBuf::from(text));
    } else {
        candidates.push(cwd.join(text));
        candidates.push(project_root.join(text));
        if let Some(stripped) = text.strip_prefix("a/").or_else(|| text.strip_prefix("b/")) {
            if !stripped.is_empty() && !Path::new(stripped).is_absolute() {
                candidates.push(cwd.join(stripped));
                candidates.push(project_root.join(stripped));
            }
        }
    }

    for cand in candidates {
        let Ok(canon) = fs::canonicalize(&cand) else { continue };
        let Ok(meta) = fs::metadata(&canon) else { continue };
        if !meta.is_file() {
            continue;
        }
        let Ok(rel) = canon.strip_prefix(&root_canon) else { continue };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        return Some((canon, rel_str));
    }
    None
}

/// Étiquettes clavier pour `n` candidats : 1 lettre si `n ≤ 26`, sinon 2 lettres (676 max).
pub fn hint_labels(n: usize) -> Vec<String> {
    let alpha: Vec<char> = HINT_ALPHABET.chars().collect();
    let len = alpha.len();
    if n == 0 {
        return Vec::new();
    }
    if n <= len {
        return alpha[..n].iter().map(|c| c.to_string()).collect();
    }
    let count = n.min(len * len);
    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        let mut s = String::with_capacity(2);
        s.push(alpha[idx / len]);
        s.push(alpha[idx % len]);
        out.push(s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let id = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("sidetty-links-{tag}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn simple_url() {
        let found = find_urls("voir https://example.com/path?a=1&b=2 ici");
        assert_eq!(
            found,
            vec![LinkSpan { start: 5, end: 37, text: "https://example.com/path?a=1&b=2".into() }]
        );
    }

    #[test]
    fn trailing_punctuation_is_stripped() {
        assert_eq!(find_urls("Lien : https://example.com.").first().unwrap().text, "https://example.com");
        assert_eq!(find_urls("(https://example.com), suite").first().unwrap().text, "https://example.com");
        assert_eq!(find_urls("Est-ce https://example.com?").first().unwrap().text, "https://example.com");
        assert_eq!(find_urls("[http://a.test/x];").first().unwrap().text, "http://a.test/x");
        assert_eq!(find_urls("{ftp://files.test/a}:!").first().unwrap().text, "ftp://files.test/a");
    }

    #[test]
    fn url_in_parens_or_angle_brackets() {
        let in_parens = find_urls("(https://example.org/doc)");
        assert_eq!(in_parens, vec![LinkSpan { start: 1, end: 24, text: "https://example.org/doc".into() }]);

        let in_angles = find_urls("<file:///tmp/rapport.txt>");
        assert_eq!(in_angles, vec![LinkSpan { start: 1, end: 24, text: "file:///tmp/rapport.txt".into() }]);
    }

    #[test]
    fn two_urls_on_one_line() {
        let line = "voir http://a.example et https://b.example/ok.";
        let found = find_urls(line);
        assert_eq!(
            found,
            vec![
                LinkSpan { start: 5, end: 21, text: "http://a.example".into() },
                LinkSpan { start: 25, end: 45, text: "https://b.example/ok".into() },
            ]
        );
    }

    #[test]
    fn rejects_word_prefix_before_scheme() {
        assert!(find_urls("xhttps://a").is_empty());
        assert!(find_urls("1http://a").is_empty());
        assert!(find_urls("_ftp://a").is_empty());
        assert!(find_urls("éhttps://a").is_empty());
    }

    #[test]
    fn uppercase_scheme_is_accepted() {
        let found = find_urls("HTTPS://EXAMPLE.COM");
        assert_eq!(found, vec![LinkSpan { start: 0, end: 19, text: "HTTPS://EXAMPLE.COM".into() }]);
    }

    #[test]
    fn accented_chars_before_url_use_char_indices() {
        let line = "été déjà : https://example.fr/a";
        let found = find_urls(line);
        assert_eq!(found, vec![LinkSpan { start: 11, end: 31, text: "https://example.fr/a".into() }]);
        let chars: Vec<char> = line.chars().collect();
        let slice: String = chars[found[0].start..found[0].end].iter().collect();
        assert_eq!(slice, "https://example.fr/a");
    }

    #[test]
    fn bare_scheme_is_not_a_link() {
        assert!(find_urls("https://").is_empty());
        assert!(find_urls("https:// ").is_empty());
        assert!(find_urls("http://...").is_empty());
        assert!(find_urls("file://),").is_empty());
    }

    #[test]
    fn shared_fixtures_match_find_links() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/links/cases.toml");
        let raw = fs::read_to_string(path).expect("tests/fixtures/links/cases.toml manquant");
        let table: toml::Table = raw.parse().expect("cases.toml invalide");
        let cases = table.get("case").and_then(|v| v.as_array()).expect("tableau [[case]] manquant");
        assert!(cases.len() >= 30, "au moins 30 cas attendus, trouvé {}", cases.len());

        for case in cases {
            let tbl = case.as_table().unwrap();
            let name = tbl.get("name").and_then(|v| v.as_str()).unwrap();
            let line = tbl.get("line").and_then(|v| v.as_str()).unwrap();
            let expected: Vec<Link> = tbl
                .get("links")
                .and_then(|v| v.as_array())
                .unwrap()
                .iter()
                .map(|item| {
                    let t = item.as_table().unwrap();
                    let kind = match t.get("kind").and_then(|v| v.as_str()).unwrap() {
                        "url" => LinkKind::Url,
                        "path" => LinkKind::Path,
                        "commit" => LinkKind::Commit,
                        other => panic!("type inconnu {other} dans le cas {name}"),
                    };
                    Link {
                        kind,
                        start: t.get("start").and_then(|v| v.as_integer()).unwrap() as usize,
                        end: t.get("end").and_then(|v| v.as_integer()).unwrap() as usize,
                        text: t.get("text").and_then(|v| v.as_str()).unwrap().to_string(),
                        line: t.get("line").and_then(|v| v.as_integer()).map(|v| v as usize),
                        col: t.get("col").and_then(|v| v.as_integer()).map(|v| v as usize),
                    }
                })
                .collect();
            let got = find_links(line);
            assert_eq!(got, expected, "cas « {name} » sur {line:?}");
        }
    }

    #[test]
    fn resolve_path_candidates_prefixes_home_and_jail() {
        let tmp = TempDir::new("resolve");
        let home = tmp.0.join("home");
        let proj = home.join("proj");
        let sub = proj.join("sub");
        let outside = tmp.0.join("outside");
        fs::create_dir_all(proj.join("src")).unwrap();
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(proj.join("src/app.rs"), "fn main() {}\n").unwrap();
        fs::write(proj.join("root.txt"), "r\n").unwrap();
        fs::write(sub.join("local.rs"), "l\n").unwrap();
        fs::write(sub.join("root.txt"), "sub\n").unwrap();
        fs::write(outside.join("secret.txt"), "no\n").unwrap();

        let proj_canon = fs::canonicalize(&proj).unwrap();

        // Priorité à cwd sur project_root quand les deux existent.
        let (abs, rel) = resolve_path_with_home("root.txt", &sub, &proj, &home).unwrap();
        assert_eq!(abs, proj_canon.join("sub/root.txt"));
        assert_eq!(rel, "sub/root.txt");

        // Repli sur project_root quand absent de cwd.
        let (abs, rel) = resolve_path_with_home("src/app.rs", &sub, &proj, &home).unwrap();
        assert_eq!(abs, proj_canon.join("src/app.rs"));
        assert_eq!(rel, "src/app.rs");

        // Préfixes a/ et b/ (sortie de git diff).
        assert_eq!(
            resolve_path_with_home("a/src/app.rs", &sub, &proj, &home),
            Some((proj_canon.join("src/app.rs"), "src/app.rs".into()))
        );
        assert_eq!(
            resolve_path_with_home("b/local.rs", &sub, &proj, &home),
            Some((proj_canon.join("sub/local.rs"), "sub/local.rs".into()))
        );
        // Un vrai fichier dans a/ l'emporte sur le retrait du préfixe.
        fs::create_dir_all(proj.join("a/src")).unwrap();
        fs::write(proj.join("a/src/app.rs"), "real a\n").unwrap();
        assert_eq!(
            resolve_path_with_home("a/src/app.rs", &sub, &proj, &home),
            Some((proj_canon.join("a/src/app.rs"), "a/src/app.rs".into()))
        );

        // Chemin absolu et ~/… à l'intérieur du projet.
        let abs_input = proj.join("src/app.rs");
        assert_eq!(
            resolve_path_with_home(abs_input.to_str().unwrap(), &sub, &proj, &home),
            Some((proj_canon.join("src/app.rs"), "src/app.rs".into()))
        );
        assert_eq!(
            resolve_path_with_home("~/proj/src/app.rs", &sub, &proj, &home),
            Some((proj_canon.join("src/app.rs"), "src/app.rs".into()))
        );

        // Dossier, inexistant, sortie du projet (.. ou lien symbolique) → None.
        assert_eq!(resolve_path_with_home("src", &proj, &proj, &home), None);
        assert_eq!(resolve_path_with_home("absent.rs", &proj, &proj, &home), None);
        assert_eq!(resolve_path_with_home("../../outside/secret.txt", &proj, &proj, &home), None);
        assert_eq!(resolve_path_with_home(outside.join("secret.txt").to_str().unwrap(), &proj, &proj, &home), None);

        std::os::unix::fs::symlink(outside.join("secret.txt"), proj.join("escape.txt")).unwrap();
        assert_eq!(resolve_path_with_home("escape.txt", &proj, &proj, &home), None);

        std::os::unix::fs::symlink(proj.join("src/app.rs"), proj.join("inside_link.rs")).unwrap();
        assert_eq!(
            resolve_path_with_home("inside_link.rs", &proj, &proj, &home),
            Some((proj_canon.join("src/app.rs"), "src/app.rs".into()))
        );
    }

    #[test]
    fn hint_labels_single_double_and_cap() {
        assert!(hint_labels(0).is_empty());
        assert_eq!(hint_labels(1), vec!["a"]);
        assert_eq!(hint_labels(5), vec!["a", "s", "d", "f", "j"]);

        let single = hint_labels(26);
        assert_eq!(single.len(), 26);
        assert_eq!(single[0], "a");
        assert_eq!(single[25], "m");

        let double = hint_labels(27);
        assert_eq!(double.len(), 27);
        assert_eq!(double[0], "aa");
        assert_eq!(double[1], "as");
        assert_eq!(double[25], "am");
        assert_eq!(double[26], "sa");

        let capped = hint_labels(700);
        assert_eq!(capped.len(), 676);
        assert_eq!(capped[0], "aa");
        assert_eq!(capped[675], "mm");
    }
}
