//! Correspondance approximative (fuzzy) pour l'ouverture rapide de fichiers.
//!
//! Algorithme (identique côté Rust et côté Python, arithmétique entière uniquement) :
//! 1. `parse_query(saisie)` retire les espaces de bord ; si la fin correspond à `:N`
//!    (`N` entier décimal strictement positif), `N` est renvoyé comme numéro de ligne
//!    et retiré avant le découpage en mots. Le reste est découpé sur les espaces et
//!    chaque mot est normalisé par `fold`.
//! 2. `fold` applique une correspondance 1-pour-1 en minuscules sans accents (lettres
//!    latines accentuées courantes + ASCII A-Z → a-z), ce qui conserve l'alignement
//!    des indices de caractères avec le chemin d'origine (utile pour le camelCase).
//! 3. Chaque mot doit apparaître comme sous-suite du chemin normalisé ; si un seul mot
//!    échoue, le chemin est écarté. Une saisie sans mot retient tous les chemins avec
//!    le score 0.
//! 4. Pour chaque mot, le score (entier `i64`) suit trois niveaux strictement ordonnés :
//!    - Sous-chaîne du nom de fichier (base 1 000 000) : meilleur emplacement dans le
//!      nom de fichier avec bonus pour nom exact (+100 000), préfixe du nom (+50 000),
//!      début de segment (+20 000), fin de segment (+5 000) et pénalité de position
//!      (-min(décalage, 10 000)).
//!    - Sous-chaîne du chemin complet (base 500 000) : meilleur emplacement avec bonus
//!      début de segment (+20 000), fin de segment (+5 000) et pénalité de position
//!      (-min(position, 10 000)).
//!    - Sous-suite non contiguë (base 100 000) : programmation dynamique sur le chemin
//!      complet qui maximise les caractères consécutifs (+40), les débuts de segment
//!      (+30, +20 supplémentaires sur le premier caractère), les caractères situés dans
//!      le nom de fichier (+15), et pénalise les trous (-1 par caractère sauté) ainsi que
//!      la position initiale (-min(pos0, 1 000)), bornée dans [-40 000, 200 000].
//!    Un début de segment est l'indice 0, tout caractère qui suit `/`, `_`, `-` ou `.`,
//!    ou une majuscule précédée d'une minuscule ou d'un chiffre (camelCase).
//! 5. Le score total est la somme des scores de chaque mot. Départage : score décroissant,
//!    longueur du chemin (en caractères Unicode) croissante, ordre alphabétique croissant,
//!    puis indice d'origine. Au plus `MAX_RESULTS` (200) résultats.

pub const MAX_RESULTS: usize = 200;

const TIER_FILENAME: i64 = 1_000_000;
const TIER_PATH: i64 = 500_000;
const TIER_SUBSEQ: i64 = 100_000;

const BONUS_EXACT_NAME: i64 = 100_000;
const BONUS_PREFIX_NAME: i64 = 50_000;
const BONUS_START_BOUNDARY: i64 = 20_000;
const BONUS_END_BOUNDARY: i64 = 5_000;

const BONUS_CONSECUTIVE: i64 = 40;
const BONUS_CHAR_BOUNDARY: i64 = 30;
const BONUS_FIRST_BOUNDARY: i64 = 20;
const BONUS_FILENAME_CHAR: i64 = 15;
const PENALTY_GAP: i64 = 1;

const MAX_POS_PENALTY: usize = 10_000;
const MAX_SUBSEQ_START_PENALTY: usize = 1_000;
const MIN_SUBSEQ_BONUS: i64 = -40_000;
const MAX_SUBSEQ_BONUS: i64 = 200_000;
const NEG_INF: i64 = -1_000_000_000_000_000;

fn fold_char(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'a',
        'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => 'i',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => 'u',
        'ç' | 'Ç' => 'c',
        'ñ' | 'Ñ' => 'n',
        'ý' | 'ÿ' | 'Ý' | 'Ÿ' => 'y',
        c => c.to_ascii_lowercase(),
    }
}

/// Sans accents, en minuscules, avec conservation stricte des indices de caractères.
pub fn fold(s: &str) -> String {
    s.chars().map(fold_char).collect()
}

/// Découpe la saisie en mots normalisés et extrait un suffixe `:N` éventuel (numéro de ligne >= 1).
pub fn parse_query(query: &str) -> (Vec<String>, Option<usize>) {
    let trimmed = query.trim();
    let (rest, line) = match trimmed.rsplit_once(':') {
        Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => {
            match tail.parse::<usize>() {
                Ok(n) if n >= 1 => (head, Some(n)),
                _ => (trimmed, None),
            }
        }
        _ => (trimmed, None),
    };
    let words = rest
        .split_whitespace()
        .map(fold)
        .filter(|w| !w.is_empty())
        .collect();
    (words, line)
}

fn is_sep(c: char) -> bool {
    matches!(c, '/' | '_' | '-' | '.')
}

fn compute_boundaries(orig: &[char]) -> Vec<bool> {
    let mut b = Vec::with_capacity(orig.len());
    for (i, &c) in orig.iter().enumerate() {
        let is_b = if i == 0 {
            true
        } else {
            let prev = orig[i - 1];
            is_sep(prev) || (c.is_uppercase() && (prev.is_lowercase() || prev.is_ascii_digit()))
        };
        b.push(is_b);
    }
    b
}

fn is_subsequence(word: &[char], target: &[char]) -> bool {
    let mut wi = 0;
    for &c in target {
        if wi < word.len() && c == word[wi] {
            wi += 1;
            if wi == word.len() {
                return true;
            }
        }
    }
    wi == word.len()
}

fn subseq_dp(word: &[char], target: &[char], filename_start: usize, boundaries: &[bool]) -> i64 {
    let wlen = word.len();
    let m = target.len();
    let mut prev = vec![NEG_INF; m];
    for i in 0..m {
        if target[i] == word[0] {
            let b = if boundaries[i] { BONUS_CHAR_BOUNDARY + BONUS_FIRST_BOUNDARY } else { 0 };
            let f = if i >= filename_start { BONUS_FILENAME_CHAR } else { 0 };
            prev[i] = b + f - (i.min(MAX_SUBSEQ_START_PENALTY) as i64);
        }
    }
    for k in 1..wlen {
        let mut curr = vec![NEG_INF; m];
        let mut best_non_consec = NEG_INF;
        let wc = word[k];
        for i in k..m {
            if best_non_consec > NEG_INF / 2 {
                best_non_consec -= PENALTY_GAP;
            }
            if i >= 2 && prev[i - 2] > NEG_INF / 2 {
                let cand = prev[i - 2] - PENALTY_GAP;
                if cand > best_non_consec {
                    best_non_consec = cand;
                }
            }
            if target[i] == wc {
                let b = (if boundaries[i] { BONUS_CHAR_BOUNDARY } else { 0 })
                    + (if i >= filename_start { BONUS_FILENAME_CHAR } else { 0 });
                let mut best = NEG_INF;
                if prev[i - 1] > NEG_INF / 2 {
                    best = prev[i - 1] + BONUS_CONSECUTIVE + b;
                }
                if best_non_consec > NEG_INF / 2 {
                    let nc = best_non_consec + b;
                    if nc > best {
                        best = nc;
                    }
                }
                curr[i] = best;
            }
        }
        prev = curr;
    }
    prev.into_iter().max().unwrap_or(NEG_INF)
}

fn score_word(
    word: &[char],
    orig: &[char],
    folded: &[char],
    filename_start: usize,
    boundaries: &[bool],
) -> Option<i64> {
    let wlen = word.len();
    if wlen == 0 {
        return Some(0);
    }
    let n = folded.len();
    if wlen > n {
        return None;
    }

    // 1. Sous-chaîne du nom de fichier.
    let fname_len = n - filename_start;
    if wlen <= fname_len {
        let mut best: Option<i64> = None;
        for pos in filename_start..=n - wlen {
            if &folded[pos..pos + wlen] == word {
                let mut s = TIER_FILENAME;
                if pos == filename_start && wlen == fname_len {
                    s += BONUS_EXACT_NAME;
                }
                if pos == filename_start {
                    s += BONUS_PREFIX_NAME;
                }
                if boundaries[pos] {
                    s += BONUS_START_BOUNDARY;
                }
                if pos + wlen == n || is_sep(orig[pos + wlen]) {
                    s += BONUS_END_BOUNDARY;
                }
                s -= (pos - filename_start).min(MAX_POS_PENALTY) as i64;
                best = Some(match best {
                    Some(prev) => prev.max(s),
                    None => s,
                });
            }
        }
        if best.is_some() {
            return best;
        }
    }

    // 2. Sous-chaîne du chemin complet.
    {
        let mut best: Option<i64> = None;
        for pos in 0..=n - wlen {
            if &folded[pos..pos + wlen] == word {
                let mut s = TIER_PATH;
                if boundaries[pos] {
                    s += BONUS_START_BOUNDARY;
                }
                if pos + wlen == n || is_sep(orig[pos + wlen]) {
                    s += BONUS_END_BOUNDARY;
                }
                s -= pos.min(MAX_POS_PENALTY) as i64;
                best = Some(match best {
                    Some(prev) => prev.max(s),
                    None => s,
                });
            }
        }
        if best.is_some() {
            return best;
        }
    }

    // 3. Sous-suite sur le chemin complet.
    if !is_subsequence(word, folded) {
        return None;
    }
    let raw_bonus = subseq_dp(word, folded, filename_start, boundaries);
    let bonus = raw_bonus.clamp(MIN_SUBSEQ_BONUS, MAX_SUBSEQ_BONUS);
    Some(TIER_SUBSEQ + bonus)
}

/// Classe les chemins correspondant à `query` et renvoie les indices dans `paths`
/// (au plus `limit.min(MAX_RESULTS)` éléments).
pub fn rank<S: AsRef<str>>(query: &str, paths: &[S], limit: usize) -> Vec<usize> {
    let cap = limit.min(MAX_RESULTS);
    if cap == 0 || paths.is_empty() {
        return Vec::new();
    }
    let (words_str, _) = parse_query(query);
    let words: Vec<Vec<char>> = words_str.iter().map(|w| w.chars().collect()).collect();

    let mut scored: Vec<(i64, usize, &str, usize)> = Vec::new();
    for (idx, item) in paths.iter().enumerate() {
        let path = item.as_ref();
        let orig: Vec<char> = path.chars().collect();
        let char_len = orig.len();
        if words.is_empty() {
            scored.push((0, char_len, path, idx));
            continue;
        }
        let folded: Vec<char> = orig.iter().map(|&c| fold_char(c)).collect();
        let filename_start = folded.iter().rposition(|&c| c == '/').map(|p| p + 1).unwrap_or(0);
        let boundaries = compute_boundaries(&orig);
        let mut total: i64 = 0;
        let mut ok = true;
        for w in &words {
            match score_word(w, &orig, &folded, filename_start, &boundaries) {
                Some(s) => total += s,
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            scored.push((total, char_len, path, idx));
        }
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(b.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    scored.truncate(cap);
    scored.into_iter().map(|(_, _, _, idx)| idx).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::path::PathBuf;

    #[derive(Deserialize)]
    struct FixtureFile {
        case: Vec<FixtureCase>,
    }

    #[derive(Deserialize)]
    struct FixtureCase {
        name: String,
        query: String,
        paths: Vec<String>,
        limit: Option<usize>,
        expected: Vec<String>,
        expected_line: Option<usize>,
    }

    fn fixtures_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("fuzzy")
            .join("cases.toml")
    }

    #[test]
    fn shared_fuzzy_fixtures() {
        let raw = std::fs::read_to_string(fixtures_path()).expect("lecture cases.toml");
        let parsed: FixtureFile = toml::from_str(&raw).expect("parsing cases.toml");
        assert!(parsed.case.len() >= 15, "au moins 15 cas partagés attendus");
        for c in &parsed.case {
            let (_, line) = parse_query(&c.query);
            assert_eq!(line, c.expected_line, "ligne inattendue pour le cas « {} »", c.name);
            let lim = c.limit.unwrap_or(MAX_RESULTS);
            let indices = rank(&c.query, &c.paths, lim);
            let got: Vec<&str> = indices.iter().map(|&i| c.paths[i].as_str()).collect();
            let exp: Vec<&str> = c.expected.iter().map(String::as_str).collect();
            assert_eq!(got, exp, "classement inattendu pour le cas « {} »", c.name);
        }
    }

    #[test]
    fn cap_at_200_results() {
        let paths: Vec<String> = (0..260).map(|i| format!("src/file_{i:03}.rs")).collect();
        let res = rank("file", &paths, 500);
        assert_eq!(res.len(), MAX_RESULTS);
        assert_eq!(paths[res[0]], "src/file_000.rs");
        assert_eq!(paths[res[199]], "src/file_199.rs");
    }

    #[test]
    fn parse_query_edge_cases() {
        assert_eq!(parse_query(""), (vec![], None));
        assert_eq!(parse_query("   "), (vec![], None));
        assert_eq!(parse_query(":42"), (vec![], Some(42)));
        assert_eq!(parse_query("src/app.rs:12"), (vec!["src/app.rs".into()], Some(12)));
        assert_eq!(parse_query("Été café :9"), (vec!["ete".into(), "cafe".into()], Some(9)));
        assert_eq!(parse_query("app.rs:0"), (vec!["app.rs:0".into()], None));
        assert_eq!(parse_query("app.rs:abc"), (vec!["app.rs:abc".into()], None));
        assert_eq!(parse_query("app.rs:"), (vec!["app.rs:".into()], None));
    }
}
