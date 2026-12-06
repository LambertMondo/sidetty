//! Recherche dans le contenu d'un projet via `rg --json` ou `git grep`.
//! Fonctions pures (choix du moteur, construction des arguments, analyse des sorties)
//! et exécution bornée en processus fils annulable.

use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

pub const MAX_MATCHES: usize = 1_000;
pub const MAX_LINE_CHARS: usize = 200;
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_STDERR_BYTES: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Rg,
    GitGrep,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub path: String,
    pub line: usize,
    pub col: usize,
    pub text: String,
    pub ranges: Vec<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResult {
    pub matches: Vec<Match>,
    pub truncated: bool,
    pub cancelled: bool,
    pub timed_out: bool,
    pub error: Option<String>,
}

/// Choisit le moteur de recherche : `rg` s'il est disponible dans le `PATH`,
/// sinon `git grep` dans un dépôt Git, sinon aucun.
pub fn engine(rg_in_path: bool, is_git_repo: bool) -> Option<Engine> {
    if rg_in_path {
        Some(Engine::Rg)
    } else if is_git_repo {
        Some(Engine::GitGrep)
    } else {
        None
    }
}

/// Indique si l'exécutable `rg` est trouvé dans le `PATH`.
pub fn rg_available() -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join("rg");
        if let Ok(meta) = std::fs::metadata(&cand)
            && meta.is_file()
            && (meta.permissions().mode() & 0o111) != 0
        {
            return true;
        }
    }
    false
}

/// Construit le tableau d'arguments exact pour le moteur demandé.
pub fn build_argv(eng: Engine, pattern: &str, regex: bool) -> Vec<String> {
    match eng {
        Engine::Rg => {
            let mut argv = vec![
                "rg".into(),
                "--json".into(),
                "--line-number".into(),
                "--column".into(),
                "--smart-case".into(),
                "--max-columns".into(),
                "300".into(),
                "--max-columns-preview".into(),
            ];
            if !regex {
                argv.push("--fixed-strings".into());
            }
            argv.push("-e".into());
            argv.push(pattern.into());
            argv
        }
        Engine::GitGrep => {
            let mut argv = vec![
                "git".into(),
                "grep".into(),
                "-n".into(),
                "--column".into(),
                "-I".into(),
                "--untracked".into(),
                "--exclude-standard".into(),
            ];
            if !regex {
                argv.push("-F".into());
            }
            argv.push("-e".into());
            argv.push(pattern.into());
            argv
        }
    }
}

fn byte_to_char_idx(s: &str, byte_idx: usize) -> usize {
    if byte_idx >= s.len() {
        return s.chars().count();
    }
    let mut cut = byte_idx;
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    s[..cut].chars().count()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn strip_line_ending(line: &str) -> &str {
    let s = line.strip_suffix('\n').unwrap_or(line);
    s.strip_suffix('\r').unwrap_or(s)
}

#[derive(Deserialize)]
struct RgEvent {
    #[serde(rename = "type")]
    kind: String,
    data: Option<RgMatchData>,
}

#[derive(Deserialize)]
struct RgMatchData {
    path: Option<RgText>,
    lines: Option<RgText>,
    line_number: Option<usize>,
    #[serde(default)]
    submatches: Vec<RgSubmatch>,
}

#[derive(Deserialize)]
struct RgText {
    text: Option<String>,
}

#[derive(Deserialize)]
struct RgSubmatch {
    start: usize,
    end: usize,
}

/// Analyse une ligne de sortie JSON de `rg --json`. Renvoie `None` si la ligne n'est pas
/// un événement `match` UTF-8 valide.
pub fn parse_rg_json_line(line: &str) -> Option<Match> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let ev: RgEvent = serde_json::from_str(trimmed).ok()?;
    if ev.kind != "match" {
        return None;
    }
    let data = ev.data?;
    let path = data.path?.text?;
    if path.is_empty() {
        return None;
    }
    let line_num = data.line_number?;
    if line_num == 0 {
        return None;
    }
    let raw_line = data.lines?.text?;
    let clean = strip_line_ending(&raw_line);

    let mut col = 1usize;
    let mut ranges = Vec::new();
    for (idx, sub) in data.submatches.iter().enumerate() {
        let sc = byte_to_char_idx(clean, sub.start);
        let ec = byte_to_char_idx(clean, sub.end);
        if idx == 0 {
            col = sc + 1;
        }
        if sc < MAX_LINE_CHARS {
            let clipped_end = ec.min(MAX_LINE_CHARS);
            if clipped_end > sc {
                ranges.push((sc, clipped_end));
            }
        }
    }

    Some(Match {
        path,
        line: line_num,
        col,
        text: truncate_chars(clean, MAX_LINE_CHARS),
        ranges,
    })
}

/// Analyse la sortie multi-lignes de `rg --json` en ignorant les lignes illisibles.
#[cfg(test)]
pub fn parse_rg_json(output: &str) -> Vec<Match> {
    output.lines().filter_map(parse_rg_json_line).collect()
}

/// Analyse une ligne `chemin:ligne:colonne:texte` produite par `git grep -n --column`.
/// Résiste aux `:` dans le nom de fichier en cherchant le premier motif `:<chiffres>:<chiffres>:`.
pub fn parse_git_grep_line(line: &str) -> Option<Match> {
    let clean = strip_line_ending(line);
    if clean.is_empty() {
        return None;
    }
    let bytes = clean.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(rel_c1) = bytes[pos..].iter().position(|&b| b == b':') else {
            return None;
        };
        let c1 = pos + rel_c1;
        if c1 > 0 {
            let after_c1 = c1 + 1;
            if let Some(rel_c2) = bytes[after_c1..].iter().position(|&b| b == b':') {
                let c2 = after_c1 + rel_c2;
                let line_str = &clean[after_c1..c2];
                if !line_str.is_empty() && line_str.bytes().all(|b| b.is_ascii_digit()) {
                    let after_c2 = c2 + 1;
                    if let Some(rel_c3) = bytes[after_c2..].iter().position(|&b| b == b':') {
                        let c3 = after_c2 + rel_c3;
                        let col_str = &clean[after_c2..c3];
                        if !col_str.is_empty()
                            && col_str.bytes().all(|b| b.is_ascii_digit())
                            && let (Ok(line_num), Ok(col_byte)) = (line_str.parse::<usize>(), col_str.parse::<usize>())
                            && line_num >= 1
                            && col_byte >= 1
                        {
                            let path = clean[..c1].to_string();
                            let raw_text = &clean[c3 + 1..];
                            let col = byte_to_char_idx(raw_text, col_byte - 1) + 1;
                            return Some(Match {
                                path,
                                line: line_num,
                                col,
                                text: truncate_chars(raw_text, MAX_LINE_CHARS),
                                ranges: Vec::new(),
                            });
                        }
                    }
                }
            }
        }
        pos = c1 + 1;
    }
    None
}

/// Analyse la sortie complète de `git grep -n --column` en ignorant les lignes illisibles.
#[cfg(test)]
pub fn parse_git_grep(output: &str) -> Vec<Match> {
    output.lines().filter_map(parse_git_grep_line).collect()
}

/// Prépare l'extrait d'une correspondance pour l'affichage : retire l'indentation de tête,
/// remplace les tabulations par des espaces et ajuste les plages à surligner (en indices
/// de caractères). Si le moteur n'a pas fourni de plages (`git grep`) et que la recherche
/// est littérale, surligne la correspondance à partir de `m.col`.
pub fn display_snippet(m: &Match, pattern: &str, regex: bool) -> (String, Vec<(usize, usize)>) {
    let chars: Vec<char> = m.text.chars().collect();
    let raw_ranges: Vec<(usize, usize)> = if !m.ranges.is_empty() {
        m.ranges.clone()
    } else if !regex && !pattern.is_empty() {
        let start = m.col.saturating_sub(1);
        let pat_chars: Vec<char> = pattern.chars().collect();
        let end = start + pat_chars.len();
        if end <= chars.len() {
            let case_sensitive = pattern.chars().any(char::is_uppercase);
            let matched = if case_sensitive {
                chars[start..end] == pat_chars[..]
            } else {
                let slice: String = chars[start..end].iter().collect();
                slice.to_lowercase() == pattern.to_lowercase()
            };
            if matched { vec![(start, end)] } else { Vec::new() }
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    let lead = chars.iter().take_while(|c| matches!(c, ' ' | '\t')).count();
    let trimmed: String = chars[lead..].iter().map(|&c| if c == '\t' { ' ' } else { c }).collect();
    let trimmed_len = chars.len() - lead;
    let mut ranges = Vec::with_capacity(raw_ranges.len());
    for (s, e) in raw_ranges {
        let ns = s.saturating_sub(lead).min(trimmed_len);
        let ne = e.saturating_sub(lead).min(trimmed_len);
        if ne > ns {
            ranges.push((ns, ne));
        }
    }
    (trimmed, ranges)
}

fn kill_group(pid: i32) {
    if pid > 0 {
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
}

/// Lance la recherche dans `root` avec les bornes par défaut (1 000 résultats, 10 s).
pub fn run_search(root: &Path, eng: Engine, pattern: &str, regex: bool, cancel: &Arc<AtomicBool>) -> SearchResult {
    run_search_with_limits(root, eng, pattern, regex, cancel, MAX_MATCHES, DEFAULT_TIMEOUT)
}

/// Lance la recherche en processus fils avec lecture ligne à ligne, arrêt dès `max_matches`
/// correspondances, délai maximal `timeout` et annulation depuis un autre fil via `cancel`.
pub fn run_search_with_limits(
    root: &Path,
    eng: Engine,
    pattern: &str,
    regex: bool,
    cancel: &Arc<AtomicBool>,
    max_matches: usize,
    timeout: Duration,
) -> SearchResult {
    if cancel.load(Ordering::Relaxed) {
        return SearchResult {
            matches: Vec::new(),
            truncated: false,
            cancelled: true,
            timed_out: false,
            error: None,
        };
    }

    let argv = build_argv(eng, pattern, regex);
    let mut cmd = match eng {
        Engine::Rg => {
            let mut c = Command::new(&argv[0]);
            c.args(&argv[1..]);
            c
        }
        Engine::GitGrep => {
            let mut c = Command::new(&argv[0]);
            c.args(["-c", "core.quotepath=off", "-c", "color.ui=false"])
                .args(&argv[1..])
                .env("GIT_OPTIONAL_LOCKS", "0")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE");
            c
        }
    };
    cmd.current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Nouvelle session pour pouvoir tuer tout le groupe de processus sans toucher au parent.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return SearchResult {
                matches: Vec::new(),
                truncated: false,
                cancelled: false,
                timed_out: false,
                error: Some(e.to_string()),
            };
        }
    };

    let pid = child.id() as i32;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let stderr_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr {
            let cap = MAX_STDERR_BYTES as usize;
            let mut chunk = [0u8; 4096];
            while let Ok(n) = pipe.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                if buf.len() < cap {
                    let take = n.min(cap - buf.len());
                    buf.extend_from_slice(&chunk[..take]);
                }
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let done = Arc::new(AtomicBool::new(false));
    let timed_out_flag = Arc::new(AtomicBool::new(false));
    let cancelled_flag = Arc::new(AtomicBool::new(false));
    let watchdog = {
        let done = Arc::clone(&done);
        let cancel = Arc::clone(cancel);
        let timed_out_flag = Arc::clone(&timed_out_flag);
        let cancelled_flag = Arc::clone(&cancelled_flag);
        let deadline = Instant::now() + timeout;
        thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                if cancel.load(Ordering::Relaxed) {
                    cancelled_flag.store(true, Ordering::Release);
                    kill_group(pid);
                    break;
                }
                let now = Instant::now();
                if now >= deadline {
                    timed_out_flag.store(true, Ordering::Release);
                    kill_group(pid);
                    break;
                }
                let rem = deadline.saturating_duration_since(now);
                thread::sleep(rem.min(Duration::from_millis(20)));
            }
        })
    };

    let mut matches = Vec::new();
    let mut truncated = false;
    if let Some(pipe) = stdout {
        let mut reader = BufReader::new(pipe);
        let mut buf = Vec::new();
        loop {
            if cancel.load(Ordering::Relaxed) {
                cancelled_flag.store(true, Ordering::Release);
                kill_group(pid);
                break;
            }
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf);
                    let parsed = match eng {
                        Engine::Rg => parse_rg_json_line(&line),
                        Engine::GitGrep => parse_git_grep_line(&line),
                    };
                    if let Some(m) = parsed {
                        if matches.len() >= max_matches {
                            truncated = true;
                            kill_group(pid);
                            break;
                        }
                        matches.push(m);
                    }
                }
                Err(_) => break,
            }
        }
    }

    done.store(true, Ordering::Release);
    let status = child.wait().ok();
    let _ = watchdog.join();
    let stderr_text = stderr_thread.join().unwrap_or_default();

    let cancelled = cancelled_flag.load(Ordering::Acquire) || cancel.load(Ordering::Relaxed);
    let timed_out = !cancelled && timed_out_flag.load(Ordering::Acquire);
    let error = if cancelled || timed_out || truncated {
        None
    } else {
        match status.and_then(|s| s.code()) {
            Some(0) | Some(1) => None,
            code => {
                let msg = stderr_text.trim().to_string();
                Some(if msg.is_empty() {
                    format!("exit status {}", code.map_or(-1, |c| c))
                } else {
                    msg
                })
            }
        }
    };

    SearchResult {
        matches,
        truncated,
        cancelled,
        timed_out,
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("sidetty-search-test-{}-{}-{n}", std::process::id(), tag));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Deserialize)]
    struct ExpectedMatch {
        path: String,
        line: usize,
        col: usize,
        text: String,
        ranges: Vec<(usize, usize)>,
    }

    fn fixtures_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("search")
    }

    fn load_expected(name: &str) -> Vec<Match> {
        let raw = fs::read_to_string(fixtures_dir().join(name)).unwrap();
        let items: Vec<ExpectedMatch> = serde_json::from_str(&raw).unwrap();
        items
            .into_iter()
            .map(|m| Match { path: m.path, line: m.line, col: m.col, text: m.text, ranges: m.ranges })
            .collect()
    }

    #[test]
    fn engine_and_argv() {
        assert_eq!(engine(true, true), Some(Engine::Rg));
        assert_eq!(engine(true, false), Some(Engine::Rg));
        assert_eq!(engine(false, true), Some(Engine::GitGrep));
        assert_eq!(engine(false, false), None);

        assert_eq!(
            build_argv(Engine::Rg, "foo", false),
            vec![
                "rg", "--json", "--line-number", "--column", "--smart-case",
                "--max-columns", "300", "--max-columns-preview", "--fixed-strings", "-e", "foo"
            ]
        );
        assert_eq!(
            build_argv(Engine::Rg, "foo.*bar", true),
            vec![
                "rg", "--json", "--line-number", "--column", "--smart-case",
                "--max-columns", "300", "--max-columns-preview", "-e", "foo.*bar"
            ]
        );
        assert_eq!(
            build_argv(Engine::GitGrep, "foo", false),
            vec!["git", "grep", "-n", "--column", "-I", "--untracked", "--exclude-standard", "-F", "-e", "foo"]
        );
        assert_eq!(
            build_argv(Engine::GitGrep, "foo.*bar", true),
            vec!["git", "grep", "-n", "--column", "-I", "--untracked", "--exclude-standard", "-e", "foo.*bar"]
        );
    }

    #[test]
    fn shared_search_fixtures() {
        let rg_raw = fs::read_to_string(fixtures_dir().join("rg-real.jsonl")).unwrap();
        let rg_exp = load_expected("rg-real.expected.json");
        assert_eq!(parse_rg_json(&rg_raw), rg_exp);

        let gg_raw = fs::read_to_string(fixtures_dir().join("git-grep-real.txt")).unwrap();
        let gg_exp = load_expected("git-grep-real.expected.json");
        assert_eq!(parse_git_grep(&gg_raw), gg_exp);
    }

    #[test]
    fn ignores_unreadable_lines() {
        let bad_rg = "not json\n{\"type\":\"match\",\"data\":{\"path\":{\"bytes\":\"YQ==\"},\"lines\":{\"text\":\"x\"},\"line_number\":1}}\n{\"type\":\"begin\"}\n";
        assert!(parse_rg_json(bad_rg).is_empty());

        let bad_gg = "no colons\nfoo:bar:baz:text\n:1:1:empty path\nfoo:0:1:zero line\nfoo:1:0:zero col\n";
        assert!(parse_git_grep(bad_gg).is_empty());
    }

    #[test]
    fn run_search_git_grep_and_rg_in_temp_repo() {
        let tmp = TempDir::new("run");
        let root = tmp.path();
        let out = Command::new("git").args(["init", "-q"]).current_dir(root).output().unwrap();
        assert!(out.status.success());

        fs::create_dir_all(root.join("sub dir")).unwrap();
        fs::write(root.join("sub dir/note:1.txt"), "été: café et café\n").unwrap();
        let mut many = String::new();
        for i in 0..30 {
            many.push_str(&format!("ligne {i} café\n"));
        }
        fs::write(root.join("many.txt"), many).unwrap();

        let engines: Vec<Engine> = if rg_available() {
            vec![Engine::GitGrep, Engine::Rg]
        } else {
            vec![Engine::GitGrep]
        };

        for eng in engines {
            let cancel = Arc::new(AtomicBool::new(false));
            let res = run_search(root, eng, "café", false, &cancel);
            assert!(res.error.is_none(), "{eng:?}: {:?}", res.error);
            assert!(!res.truncated);
            assert!(!res.cancelled);
            assert!(!res.timed_out);
            assert_eq!(res.matches.len(), 31, "{eng:?}");
            let note = res.matches.iter().find(|m| m.path == "sub dir/note:1.txt").expect("note:1.txt");
            assert_eq!(note.line, 1);
            assert_eq!(note.col, 6);
            if eng == Engine::Rg {
                assert_eq!(note.ranges, vec![(5, 9), (13, 17)]);
            }

            // Troncature.
            let res_trunc = run_search_with_limits(root, eng, "café", false, &cancel, 5, DEFAULT_TIMEOUT);
            assert!(res_trunc.truncated, "{eng:?}");
            assert_eq!(res_trunc.matches.len(), 5, "{eng:?}");
            assert!(res_trunc.error.is_none());

            // Aucune correspondance : pas une erreur.
            let res_empty = run_search(root, eng, "introuvable_xyz_987", false, &cancel);
            assert!(res_empty.matches.is_empty());
            assert!(res_empty.error.is_none());

            // Regex invalide : message d'erreur remonté.
            let res_err = run_search(root, eng, "[invalide", true, &cancel);
            assert!(res_err.error.is_some(), "{eng:?} devrait renvoyer une erreur regex");

            // Annulation préalable.
            let pre_cancel = Arc::new(AtomicBool::new(true));
            let res_cancel = run_search(root, eng, "café", false, &pre_cancel);
            assert!(res_cancel.cancelled);
            assert!(res_cancel.matches.is_empty());
        }
    }

    #[test]
    fn display_snippet_trims_indent_and_falls_back_for_git_grep() {
        let m_rg = Match {
            path: "a.rs".into(),
            line: 1,
            col: 5,
            text: "  \tété café".into(),
            ranges: vec![(3, 6), (7, 11)],
        };
        assert_eq!(display_snippet(&m_rg, "café", false), ("été café".into(), vec![(0, 3), (4, 8)]));

        let m_gg = Match {
            path: "a.rs".into(),
            line: 1,
            col: 7,
            text: "  été café".into(),
            ranges: Vec::new(),
        };
        assert_eq!(display_snippet(&m_gg, "café", false), ("été café".into(), vec![(4, 8)]));
        assert_eq!(display_snippet(&m_gg, "café", true), ("été café".into(), Vec::new()));

        let m_ci = Match {
            path: "a.rs".into(),
            line: 1,
            col: 7,
            text: "  été Café".into(),
            ranges: Vec::new(),
        };
        assert_eq!(display_snippet(&m_ci, "café", false), ("été Café".into(), vec![(4, 8)]));
        assert_eq!(display_snippet(&m_ci, "CAFÉ", false), ("été Café".into(), Vec::new()));
    }
}
