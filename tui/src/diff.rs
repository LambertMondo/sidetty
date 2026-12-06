//! Modèle d'un diff unifié (`git diff`, `git show`) pour l'affichage : lignes typées avec leurs
//! numéros, parties modifiées à l'intérieur des lignes, lignes appariées pour l'affichage côte à
//! côte, débuts des blocs modifiés. Calculs purs ; même logique dans
//! `gtk/sidetty/diff_model.py`, vérifiée par `tests/fixtures/diff/cases.toml`.

/// Au-delà, le reste du diff n'est pas affiché.
pub const MAX_LINES: usize = 40_000;
/// Au-delà (en morceaux), une ligne n'est pas comparée mot à mot.
const MAX_TOKENS: usize = 300;

const META: [&str; 14] = [
    "index ", "--- ", "+++ ", "new file mode", "deleted file mode", "similarity index", "dissimilarity index",
    "rename from", "rename to", "copy from", "copy to", "old mode", "new mode", "Binary files",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Hors d'un fichier : en-tête de commit, message…
    Header,
    /// `diff --git …`
    File,
    /// `index …`, `--- a/…`, `+++ b/…`, modes, renommages.
    Meta,
    /// `@@ -a,b +c,d @@`
    Hunk,
    Context,
    Del,
    Add,
    /// `\ No newline at end of file`
    NoNewline,
}

impl Kind {
    /// Nom du type, comme dans les données de test partagées.
    #[cfg(test)]
    pub fn name(self) -> &'static str {
        match self {
            Kind::Header => "header",
            Kind::File => "file",
            Kind::Meta => "meta",
            Kind::Hunk => "hunk",
            Kind::Context => "context",
            Kind::Del => "del",
            Kind::Add => "add",
            Kind::NoNewline => "nonewline",
        }
    }

    pub fn is_change(self) -> bool {
        matches!(self, Kind::Del | Kind::Add)
    }

    pub fn is_code(self) -> bool {
        matches!(self, Kind::Context | Kind::Del | Kind::Add)
    }
}

/// Une ligne du diff. Pour les lignes de code, `text` est le contenu sans le signe (`+`, `-`,
/// espace) ; sinon, la ligne entière. Tabulations remplacées par 4 espaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub kind: Kind,
    pub text: String,
    pub old: Option<usize>,
    pub new: Option<usize>,
    /// Fichier auquel la ligne appartient (indice dans `Model::files`).
    pub file: Option<usize>,
}

/// Une ligne de l'affichage côte à côte : pleine largeur (fichier, bloc…) ou paire
/// avant / après (une case vide quand une ligne n'a pas de vis-à-vis).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitRow {
    Full(usize),
    Pair(Option<usize>, Option<usize>),
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub rows: Vec<Row>,
    /// Chemin de chaque fichier du diff (pour la coloration syntaxique).
    pub files: Vec<String>,
    /// Parties modifiées de chaque ligne (positions en caractères), vide si aucune.
    pub emphasis: Vec<Vec<(usize, usize)>>,
    /// Nombre de lignes non affichées (diff trop long).
    pub truncated: usize,
}

/// Chemin du fichier d'une ligne `diff --git a/x b/y` (ou `diff --cc x`).
fn path_from_diff_line(line: &str) -> String {
    if let Some(i) = line.rfind(" b/") {
        return line[i + 3..].to_string();
    }
    line.split_whitespace().last().unwrap_or("").to_string()
}

/// Chemin d'une ligne `+++ b/x` ou `--- a/x` ; `None` pour `/dev/null`.
fn path_from_marker(line: &str) -> Option<String> {
    let rest = line[4..].split('\t').next().unwrap_or("").trim_end();
    if rest == "/dev/null" || rest.is_empty() {
        return None;
    }
    Some(rest.strip_prefix("a/").or_else(|| rest.strip_prefix("b/")).unwrap_or(rest).to_string())
}

/// Numéros de début `(old, new, prefix_len)` d'un en-tête de bloc `@@ -a,b +c,d @@` ou `@@@ … @@@`.
fn hunk_starts(line: &str) -> Option<(usize, usize, usize)> {
    let at_count = line.bytes().take_while(|&b| b == b'@').count();
    if at_count < 2 || line.as_bytes().get(at_count) != Some(&b' ') {
        return None;
    }
    let mut old = None;
    let mut new = None;
    let first = |s: &str| s.split(',').next().and_then(|n| n.parse::<usize>().ok());
    for word in line[at_count + 1..].split_whitespace() {
        if word.starts_with('@') {
            break;
        }
        if let Some(rest) = word.strip_prefix('-') {
            if old.is_none() {
                old = Some(first(rest)?);
            }
        } else if let Some(rest) = word.strip_prefix('+') {
            if new.is_none() {
                new = Some(first(rest)?);
            }
        }
    }
    Some((old?, new?, at_count - 1))
}

/// Analyse un diff unifié (standard ou combiné `diff --cc`).
pub fn parse(text: &str) -> Model {
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let mut model = Model { truncated: lines.len().saturating_sub(MAX_LINES), ..Model::default() };
    let (mut old, mut new) = (0usize, 0usize);
    let mut in_hunk = false;
    let mut prefix_len = 1usize;
    let mut file: Option<usize> = None;
    for raw in lines.into_iter().take(MAX_LINES) {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let expanded = line.replace('\t', "    ");
        let row = if line.starts_with("diff --git") || line.starts_with("diff --cc") || line.starts_with("diff --combined") {
            in_hunk = false;
            prefix_len = if line.starts_with("diff --cc") || line.starts_with("diff --combined") { 2 } else { 1 };
            model.files.push(path_from_diff_line(line));
            file = Some(model.files.len() - 1);
            Row { kind: Kind::File, text: expanded, old: None, new: None, file }
        } else if !in_hunk && META.iter().any(|m| line.starts_with(m)) {
            if line.starts_with("+++ ") || line.starts_with("--- ") {
                if let (Some(f), Some(path)) = (file, path_from_marker(line)) {
                    if line.starts_with("+++ ") || model.files[f].is_empty() {
                        model.files[f] = path;
                    }
                }
            }
            Row { kind: Kind::Meta, text: expanded, old: None, new: None, file }
        } else if line.starts_with("@@") {
            if let Some((o, n, plen)) = hunk_starts(line) {
                old = o;
                new = n;
                prefix_len = plen;
            }
            in_hunk = true;
            Row { kind: Kind::Hunk, text: expanded, old: None, new: None, file }
        } else if in_hunk && line.starts_with('\\') {
            Row { kind: Kind::NoNewline, text: expanded, old: None, new: None, file }
        } else if in_hunk
            && line.len() >= prefix_len
            && line.as_bytes()[..prefix_len].iter().all(|b| matches!(b, b' ' | b'+' | b'-'))
        {
            let prefix = &line.as_bytes()[..prefix_len];
            let content = line[prefix_len..].replace('\t', "    ");
            let has_minus = prefix.contains(&b'-');
            let has_plus = prefix.contains(&b'+');
            // Dans un diff combiné (`diff --cc`), la colonne 0 correspond au premier parent (`old`).
            let in_old = if has_minus { prefix[0] == b'-' } else { prefix[0] == b' ' };
            let in_new = !has_minus;
            let row_old = if in_old {
                old += 1;
                Some(old - 1)
            } else {
                None
            };
            let row_new = if in_new {
                new += 1;
                Some(new - 1)
            } else {
                None
            };
            let kind = if has_minus {
                Kind::Del
            } else if has_plus {
                Kind::Add
            } else {
                Kind::Context
            };
            Row { kind, text: content, old: row_old, new: row_new, file }
        } else {
            in_hunk = false;
            prefix_len = 1;
            file = None;
            Row { kind: Kind::Header, text: expanded, old: None, new: None, file: None }
        };
        model.rows.push(row);
    }
    model.emphasis = vec![Vec::new(); model.rows.len()];
    for (dels, adds) in change_groups(&model.rows) {
        for (&d, &a) in dels.iter().zip(adds.iter()) {
            if let Some((left, right)) = intraline(&model.rows[d].text, &model.rows[a].text) {
                model.emphasis[d] = left;
                model.emphasis[a] = right;
            }
        }
    }
    model
}

/// Groupes de lignes modifiées : lignes retirées puis lignes ajoutées qui les suivent
/// (en sautant un éventuel `\ No newline at end of file` intercalé).
fn change_groups(rows: &[Row]) -> Vec<(Vec<usize>, Vec<usize>)> {
    let mut groups = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        if !rows[i].kind.is_change() {
            i += 1;
            continue;
        }
        let mut dels = Vec::new();
        while i < rows.len() && rows[i].kind == Kind::Del {
            dels.push(i);
            i += 1;
        }
        while i < rows.len() && rows[i].kind == Kind::NoNewline {
            i += 1;
        }
        let mut adds = Vec::new();
        while i < rows.len() && rows[i].kind == Kind::Add {
            adds.push(i);
            i += 1;
        }
        groups.push((dels, adds));
    }
    groups
}

/// Lignes de l'affichage côte à côte.
pub fn split_rows(rows: &[Row]) -> Vec<SplitRow> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        match rows[i].kind {
            Kind::Context => {
                out.push(SplitRow::Pair(Some(i), Some(i)));
                i += 1;
            }
            Kind::Del | Kind::Add => {
                let mut dels = Vec::new();
                while i < rows.len() && rows[i].kind == Kind::Del {
                    dels.push(i);
                    i += 1;
                }
                let mut trail_nnl = Vec::new();
                while i < rows.len() && rows[i].kind == Kind::NoNewline {
                    trail_nnl.push(i);
                    i += 1;
                }
                let mut adds = Vec::new();
                while i < rows.len() && rows[i].kind == Kind::Add {
                    adds.push(i);
                    i += 1;
                }
                for t in 0..dels.len().max(adds.len()) {
                    out.push(SplitRow::Pair(dels.get(t).copied(), adds.get(t).copied()));
                }
                for n_idx in trail_nnl {
                    out.push(SplitRow::Full(n_idx));
                }
            }
            _ => {
                out.push(SplitRow::Full(i));
                i += 1;
            }
        }
    }
    out
}

/// Débuts des blocs modifiés (lignes retirées ou ajoutées qui se suivent), en indices de lignes.
pub fn change_starts(rows: &[Row]) -> Vec<usize> {
    (0..rows.len())
        .filter(|&i| {
            if !rows[i].kind.is_change() {
                return false;
            }
            let mut prev = i;
            while prev > 0 && rows[prev - 1].kind == Kind::NoNewline {
                prev -= 1;
            }
            prev == 0 || !rows[prev - 1].kind.is_change()
        })
        .collect()
}

/// Débuts des blocs modifiés de l'affichage côte à côte, en indices de `split`.
pub fn split_change_starts(rows: &[Row], split: &[SplitRow]) -> Vec<usize> {
    let changed = |s: &SplitRow| match *s {
        SplitRow::Pair(l, r) => l.is_some_and(|i| rows[i].kind.is_change()) || r.is_some_and(|i| rows[i].kind.is_change()),
        SplitRow::Full(_) => false,
    };
    (0..split.len()).filter(|&i| changed(&split[i]) && (i == 0 || !changed(&split[i - 1]))).collect()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Morceaux d'une ligne : mots (lettres, chiffres, `_`), suites d'espaces, autres caractères seuls.
fn tokenize(chars: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let mut j = i + 1;
        if is_word(c) {
            while j < chars.len() && is_word(chars[j]) {
                j += 1;
            }
        } else if c.is_whitespace() {
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
        }
        out.push((i, j));
        i = j;
    }
    out
}

/// Parties modifiées de deux lignes appariées (retirée, ajoutée), en positions de caractères,
/// d'après la plus longue suite commune de morceaux. `None` si les lignes sont identiques, trop
/// longues, ou trop différentes pour que le détail aide (moins de 40 % en commun).
pub fn intraline(a: &str, b: &str) -> Option<(Vec<(usize, usize)>, Vec<(usize, usize)>)> {
    if a == b {
        return None;
    }
    let (ca, cb): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (ta, tb) = (tokenize(&ca), tokenize(&cb));
    if ta.len() > MAX_TOKENS || tb.len() > MAX_TOKENS {
        return None;
    }
    let tok = |c: &[char], t: (usize, usize)| c[t.0..t.1].to_vec();
    let (n, m) = (ta.len(), tb.len());
    // dp[i][j] : longueur de la plus longue suite commune de ta[i..] et tb[j..].
    let mut dp = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if tok(&ca, ta[i]) == tok(&cb, tb[j]) { dp[i + 1][j + 1] + 1 } else { dp[i + 1][j].max(dp[i][j + 1]) };
        }
    }
    let (mut ma, mut mb) = (vec![false; n], vec![false; m]);
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if tok(&ca, ta[i]) == tok(&cb, tb[j]) {
            ma[i] = true;
            mb[j] = true;
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    let nonws = |c: &[char], s: usize, e: usize| c[s..e].iter().filter(|ch| !ch.is_whitespace()).count();
    let common: usize = ta.iter().zip(&ma).filter(|(_, m)| **m).map(|(t, _)| nonws(&ca, t.0, t.1)).sum();
    let total = nonws(&ca, 0, ca.len()) + nonws(&cb, 0, cb.len());
    if total == 0 || 5 * common < total {
        return None;
    }
    let left = ranges(&ca, &ta, &ma);
    let right = ranges(&cb, &tb, &mb);
    if left.is_empty() && right.is_empty() {
        return None;
    }
    Some((left, right))
}

/// Suites de morceaux non communs, réunies quand seul un espace les sépare.
fn ranges(chars: &[char], tokens: &[(usize, usize)], matched: &[bool]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (t, m) in tokens.iter().zip(matched) {
        if *m {
            continue;
        }
        match out.last_mut() {
            Some(last) if chars[last.1..t.0].iter().all(|c| c.is_whitespace()) => last.1 = t.1,
            _ => out.push(*t),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixtures() -> toml::Table {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/diff/cases.toml");
        fs::read_to_string(path).expect("tests/fixtures/diff/cases.toml manquant").parse().expect("cases.toml invalide")
    }

    fn cases(section: &str) -> Vec<toml::Table> {
        fixtures()[section].as_array().unwrap().iter().map(|c| c.as_table().unwrap().clone()).collect()
    }

    fn num(v: &toml::Value) -> Option<usize> {
        v.as_integer().filter(|n| *n > 0).map(|n| n as usize)
    }

    fn pairs(v: Option<&toml::Value>) -> Option<Vec<(usize, usize)>> {
        v.map(|v| {
            v.as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    let p = p.as_array().unwrap();
                    (p[0].as_integer().unwrap() as usize, p[1].as_integer().unwrap() as usize)
                })
                .collect()
        })
    }

    #[test]
    fn shared_fixtures_parse() {
        for case in cases("parse") {
            let name = case["name"].as_str().unwrap();
            let model = parse(case["text"].as_str().unwrap());
            let expected = case["rows"].as_array().unwrap();
            assert_eq!(model.rows.len(), expected.len(), "cas {name} : nombre de lignes");
            for (row, exp) in model.rows.iter().zip(expected) {
                let exp = exp.as_array().unwrap();
                assert_eq!(row.kind.name(), exp[0].as_str().unwrap(), "cas {name} : {row:?}");
                assert_eq!(row.old, num(&exp[1]), "cas {name} : {row:?}");
                assert_eq!(row.new, num(&exp[2]), "cas {name} : {row:?}");
                assert_eq!(row.text, exp[3].as_str().unwrap(), "cas {name} : {row:?}");
            }
            let files: Vec<String> = case["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect();
            assert_eq!(model.files, files, "cas {name} : fichiers");
            if let Some(t) = case.get("truncated") {
                assert_eq!(model.truncated, t.as_integer().unwrap() as usize, "cas {name}");
            }
            if let Some(emph) = case.get("emphasis") {
                for e in emph.as_array().unwrap() {
                    let e = e.as_array().unwrap();
                    let row = e[0].as_integer().unwrap() as usize;
                    assert_eq!(Some(model.emphasis[row].clone()), pairs(Some(&e[1])), "cas {name} : ligne {row}");
                }
            }
        }
    }

    #[test]
    fn shared_fixtures_intraline() {
        for case in cases("intraline") {
            let name = case["name"].as_str().unwrap();
            let got = intraline(case["a"].as_str().unwrap(), case["b"].as_str().unwrap());
            let expected = pairs(case.get("old")).map(|old| (old, pairs(case.get("new")).unwrap()));
            assert_eq!(got, expected, "cas {name}");
        }
    }

    #[test]
    fn shared_fixtures_split() {
        for case in cases("split") {
            let name = case["name"].as_str().unwrap();
            let model = parse(case["text"].as_str().unwrap());
            let split = split_rows(&model.rows);
            let expected: Vec<SplitRow> = case["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    let r = r.as_array().unwrap();
                    let idx = |v: &toml::Value| Some(v.as_integer().unwrap()).filter(|n| *n >= 0).map(|n| n as usize);
                    match r[0].as_str().unwrap() {
                        "full" => SplitRow::Full(r[1].as_integer().unwrap() as usize),
                        _ => SplitRow::Pair(idx(&r[1]), idx(&r[2])),
                    }
                })
                .collect();
            assert_eq!(split, expected, "cas {name}");
            let starts = |k: &str| case[k].as_array().unwrap().iter().map(|v| v.as_integer().unwrap() as usize).collect::<Vec<_>>();
            assert_eq!(change_starts(&model.rows), starts("starts"), "cas {name} : débuts");
            assert_eq!(split_change_starts(&model.rows, &split), starts("split_starts"), "cas {name} : débuts côte à côte");
        }
    }
}
