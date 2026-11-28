//! Repérage des URL dans une ligne logique de terminal (sans expression régulière).

/// Une URL repérée dans une ligne : indices en caractères (`end` exclu) et texte exact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkSpan {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

const SCHEMES: &[&str] = &["https://", "http://", "ftp://", "file://"];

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
