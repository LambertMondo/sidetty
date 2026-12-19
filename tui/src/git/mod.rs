//! Accès à git par sa ligne de commande. Toutes les fonctions sont bloquantes :
//! l'application les appelle depuis des threads.

pub mod diff;
pub mod graph;
pub mod worktree;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::i18n;

pub type GitResult<T> = Result<T, String>;

const MAX_OUTPUT: usize = 3_000_000;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const NETWORK_TIMEOUT: Duration = Duration::from_secs(180);
const MESSAGE_TIMEOUT: Duration = Duration::from_secs(180);

fn base_command(cwd: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    // Les chemins sélectionnés viennent du statut, jamais d'un motif de recherche.
    if matches!(args.first(), Some(&("add" | "reset" | "rm" | "checkout" | "clean" | "diff"))) && args.contains(&"--") {
        cmd.arg("--literal-pathspecs");
    }
    cmd.args(["-c", "core.quotepath=off", "-c", "color.ui=false"])
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env("PAGER", "cat")
        .env("GIT_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_PREFIX");
    cmd
}

pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Exécute `cmd` en nouvelle session avec un délai limite ; tue tout le groupe de
/// processus si l'échéance est dépassée.
pub fn run_command(cmd: Command, input: Option<&[u8]>, timeout: Duration, label: &str) -> GitResult<Output> {
    run_command_limited(cmd, input, timeout, label, u64::MAX)
}

/// Vider le tube même après la limite : Git peut encore écrire avant de terminer.
fn read_pipe(mut pipe: impl Read, max_bytes: u64) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = pipe.by_ref().take(max_bytes).read_to_end(&mut buf);
    if buf.len() as u64 == max_bytes {
        let _ = std::io::copy(&mut pipe, &mut std::io::sink());
    }
    buf
}

fn run_command_limited(mut cmd: Command, input: Option<&[u8]>, timeout: Duration, label: &str, max_bytes: u64) -> GitResult<Output> {
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Nouvelle session sans terminal de contrôle : ssh ou gpg ne peuvent pas
    // bloquer l'interface, et -pid permet de tuer tout le groupe en cas de délai dépassé.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| i18n::trf("Impossible de lancer {label} : {err}", &[("label", label), ("err", &e.to_string())]))?;
    let stdin_thread = input.map(|data| {
        let data = data.to_vec();
        let mut stdin = child.stdin.take();
        thread::spawn(move || {
            if let Some(mut pipe) = stdin.take() {
                let _ = pipe.write_all(&data);
            }
        })
    });
    let stdout_pipe = child.stdout.take().expect("stdout piped");
    let stderr_pipe = child.stderr.take().expect("stderr piped");
    let stdout_thread = thread::spawn(move || read_pipe(stdout_pipe, max_bytes));
    let stderr_thread = thread::spawn(move || read_pipe(stderr_pipe, MAX_OUTPUT as u64));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let pid = child.id() as i32;
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                    let _ = child.wait();
                    if let Some(t) = stdin_thread {
                        let _ = t.join();
                    }
                    let _ = stdout_thread.join();
                    let _ = stderr_thread.join();
                    return Err(i18n::trf(
                        "{label} : délai dépassé ({secs} s).",
                        &[("label", label), ("secs", &timeout.as_secs().to_string())],
                    ));
                }
                let remaining = deadline.saturating_duration_since(now);
                thread::sleep(remaining.min(Duration::from_millis(15)));
            }
            Err(e) => {
                if let Some(t) = stdin_thread {
                    let _ = t.join();
                }
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(i18n::trf("{label} : {err}", &[("label", label), ("err", &e.to_string())]));
            }
        }
    };
    if let Some(t) = stdin_thread {
        let _ = t.join();
    }
    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    Ok(Output { code: status.code().unwrap_or(-1), stdout, stderr })
}

pub fn run_t(cwd: &Path, args: &[&str], input: Option<&[u8]>, timeout: Duration) -> GitResult<Output> {
    let label = match args.first() {
        Some(sub) => format!("git {sub}"),
        None => "git".into(),
    };
    run_command(base_command(cwd, args), input, timeout, &label)
}

pub fn run(cwd: &Path, args: &[&str], input: Option<&[u8]>) -> GitResult<Output> {
    run_t(cwd, args, input, DEFAULT_TIMEOUT)
}

fn text(data: &[u8]) -> String {
    String::from_utf8_lossy(data).into_owned()
}

fn check(out: Output, what: &str) -> GitResult<String> {
    if out.code == 0 {
        Ok(text(&out.stdout))
    } else {
        let msg = text(if out.stderr.is_empty() { &out.stdout } else { &out.stderr }).trim().to_string();
        Err(if msg.is_empty() {
            i18n::trf("git {what} a échoué (code {code}).", &[("what", what), ("code", &out.code.to_string())])
        } else {
            msg
        })
    }
}

fn limit(mut s: String) -> String {
    if s.len() > MAX_OUTPUT {
        let mut cut = MAX_OUTPUT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push('\n');
        s.push_str(i18n::tr("… (diff tronqué : trop volumineux)"));
        s.push('\n');
    }
    s
}

// --------------------------------------------------------------------------- //
// Modèles
// --------------------------------------------------------------------------- //

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Conflict,
    Staged,
    Unstaged,
    Untracked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub code: char,
    pub group: Group,
    pub orig_path: Option<String>,
}

impl Change {
    pub fn paths(&self) -> Vec<String> {
        let mut v = vec![self.path.clone()];
        if let Some(orig) = &self.orig_path {
            v.push(orig.clone());
        }
        v
    }

    pub fn label(&self) -> &'static str {
        match (self.group, self.code) {
            (Group::Conflict, _) => i18n::tr("en conflit"),
            (_, 'M') => i18n::tr("modifié"),
            (_, 'A') => i18n::tr("ajouté"),
            (_, 'D') => i18n::tr("supprimé"),
            (_, 'R') => i18n::tr("renommé"),
            (_, 'C') => i18n::tr("copié"),
            (_, 'T') => i18n::tr("type modifié"),
            (_, 'U') => i18n::tr("non suivi"),
            _ => i18n::tr("modifié"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub branch: Option<String>,
    pub oid: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub stash_count: u32,
    pub staged: Vec<Change>,
    pub unstaged: Vec<Change>,
    pub untracked: Vec<Change>,
    pub conflicts: Vec<Change>,
    pub operation: Option<String>,
    pub remotes: Vec<String>,
    pub refs_sig: u64,
    // Un statut est remplacé en bloc à chaque rafraîchissement.
    pub unique_paths: std::sync::OnceLock<usize>,
    pub working_order: std::sync::OnceLock<Vec<usize>>,
}

impl Status {
    pub fn has_changes(&self) -> bool {
        !(self.staged.is_empty() && self.unstaged.is_empty() && self.untracked.is_empty() && self.conflicts.is_empty())
    }

    pub fn total(&self) -> usize {
        *self.unique_paths.get_or_init(|| {
            let mut paths: Vec<_> = self.conflicts.iter().chain(&self.staged)
                .chain(&self.unstaged).chain(&self.untracked).map(|c| c.path.as_str()).collect();
            paths.sort_unstable();
            paths.dedup();
            paths.len()
        })
    }

    pub fn change_count(&self) -> usize {
        self.conflicts.len() + self.staged.len() + self.unstaged.len() + self.untracked.len()
    }

    /// Même ordre pour le rendu et les actions. Seuls les indices du groupe mixte
    /// sont triés, une fois par statut, sans recopier les noms de fichier.
    pub fn change(&self, index: usize) -> Option<&Change> {
        if index < self.conflicts.len() {
            return self.conflicts.get(index);
        }
        let index = index - self.conflicts.len();
        if index < self.staged.len() {
            return self.staged.get(index);
        }
        let index = index - self.staged.len();
        let working = |i: usize| {
            if i < self.unstaged.len() { self.unstaged.get(i) } else { self.untracked.get(i - self.unstaged.len()) }
        };
        if self.unstaged.is_empty() || self.untracked.is_empty() {
            return working(index);
        }
        let order = self.working_order.get_or_init(|| {
            let mut indices: Vec<_> = (0..self.unstaged.len() + self.untracked.len()).collect();
            indices.sort_by_cached_key(|&i| working(i).unwrap().path.to_lowercase());
            indices
        });
        working(*order.get(index)?)
    }
}

#[derive(Clone, Debug)]
pub struct Branch {
    pub name: String,
    pub remote: bool,
    pub current: bool,
    pub upstream: Option<String>,
    pub merged: bool,
    pub date: i64,
    pub subject: String,
    pub worktree_path: Option<PathBuf>,
}

/// Branche locale d'un dépôt, pour la liste des projets : `current` si c'est celle du dossier du
/// dépôt, `worktree_path` si un autre dossier (un worktree) l'a ouverte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalBranch {
    pub name: String,
    pub current: bool,
    pub worktree_path: Option<PathBuf>,
    pub date: i64,
}

/// Format de `git for-each-ref` lu par [`parse_local_branches`].
pub const LOCAL_BRANCHES_FORMAT: &str = "%(refname)%00%(HEAD)%00%(worktreepath)%00%(committerdate:unix)";

/// Lit la sortie de `git for-each-ref --format=LOCAL_BRANCHES_FORMAT refs/heads`. Le nom vient de
/// `refname` sans `refs/heads/` : la forme courte de git ajouterait `heads/` quand un tag porte le
/// même nom. Le dossier du dépôt lui-même (`repo_root`) n'est pas un worktree de la branche
/// courante. Même lecture dans `gtk/sidetty/git/__init__.py` (`tests/fixtures/branches/cases.toml`).
pub fn parse_local_branches(output: &str, repo_root: Option<&Path>) -> Vec<LocalBranch> {
    let root = repo_root.map(|r| r.canonicalize().unwrap_or_else(|_| r.to_path_buf()));
    let mut result = Vec::new();
    for line in output.split('\n') {
        let parts: Vec<&str> = line.split('\0').collect();
        if parts.len() < 4 {
            continue;
        }
        let Some(name) = parts[0].strip_prefix("refs/heads/").filter(|n| !n.is_empty()) else { continue };
        let current = parts[1] == "*";
        let worktree_path = Some(parts[2]).filter(|p| !p.is_empty()).map(PathBuf::from).filter(|p| {
            let canon = p.canonicalize().unwrap_or_else(|_| p.clone());
            !current && root.as_ref() != Some(&canon)
        });
        let date = parts[3].trim().parse().unwrap_or(0);
        result.push(LocalBranch { name: name.to_string(), current, worktree_path, date });
    }
    result
}

/// Nom de branche affichable : caractères de contrôle et de sens de lecture (qui feraient passer
/// un nom pour un autre à l'écran) remplacés par �. Même règle dans `gtk/sidetty/git/__init__.py`.
pub fn display_ref(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '\u{fffd}',
            c => c,
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefKind {
    Head,
    Branch,
    Remote,
    Tag,
}

#[derive(Clone, Debug)]
pub struct Commit {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub date: i64,
    pub refs: Vec<(RefKind, String)>,
    pub subject: String,
}

// --------------------------------------------------------------------------- //
// Analyse
// --------------------------------------------------------------------------- //

pub fn parse_status(data: &[u8]) -> Status {
    let mut st = Status::default();
    let parts: Vec<&[u8]> = data.split(|b| *b == 0).collect();
    let mut i = 0;
    while i < parts.len() {
        let rec = text(parts[i]);
        i += 1;
        if rec.is_empty() {
            continue;
        }
        let kind = rec.as_bytes()[0];
        match kind {
            b'#' => {
                let Some(body) = rec.strip_prefix("# ") else {
                    continue;
                };
                let (key, value) = body.split_once(' ').unwrap_or((body, ""));
                match key {
                    "branch.oid" => st.oid = (value != "(initial)").then(|| value.to_string()),
                    "branch.head" => st.branch = (value != "(detached)").then(|| value.to_string()),
                    "branch.upstream" => st.upstream = Some(value.to_string()),
                    "branch.ab" => {
                        let mut it = value.split_whitespace();
                        st.ahead = it.next().and_then(|a| a.trim_start_matches('+').parse().ok()).unwrap_or(0);
                        st.behind = it.next().and_then(|b| b.trim_start_matches('-').parse().ok()).unwrap_or(0);
                    }
                    "stash" => st.stash_count = value.parse().unwrap_or(0),
                    _ => {}
                }
            }
            b'1' | b'2' => {
                let n = if kind == b'1' { 9 } else { 10 };
                let fields: Vec<&str> = rec.splitn(n, ' ').collect();
                if fields.len() < n {
                    continue;
                }
                let xy: Vec<char> = fields[1].chars().collect();
                if xy.len() < 2 {
                    continue;
                }
                let path = fields[n - 1].to_string();
                let mut orig = None;
                if kind == b'2' && i < parts.len() {
                    orig = Some(text(parts[i]));
                    i += 1;
                }
                if xy[0] != '.' {
                    let keep_orig = matches!(xy[0], 'R' | 'C');
                    st.staged.push(Change {
                        path: path.clone(),
                        code: xy[0],
                        group: Group::Staged,
                        orig_path: if keep_orig { orig.clone() } else { None },
                    });
                }
                if xy[1] != '.' {
                    st.unstaged.push(Change { path, code: xy[1], group: Group::Unstaged, orig_path: None });
                }
            }
            b'u' => {
                let fields: Vec<&str> = rec.splitn(11, ' ').collect();
                if let Some(path) = fields.get(10) {
                    st.conflicts.push(Change { path: path.to_string(), code: '!', group: Group::Conflict, orig_path: None });
                }
            }
            b'?' => {
                if let Some(path) = rec.strip_prefix("? ").filter(|p| !p.is_empty()) {
                    st.untracked.push(Change { path: path.to_string(), code: 'U', group: Group::Untracked, orig_path: None });
                }
            }
            _ => {}
        }
    }
    for group in [&mut st.staged, &mut st.unstaged, &mut st.untracked, &mut st.conflicts] {
        group.sort_by_cached_key(|c| c.path.to_lowercase());
    }
    st
}

fn parse_decorations(deco: &str) -> Vec<(RefKind, String)> {
    let mut refs = Vec::new();
    for item in deco.split(", ").map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(name) = item.strip_prefix("HEAD -> ") {
            refs.push((RefKind::Head, name.trim_start_matches("refs/heads/").to_string()));
        } else if item == "HEAD" {
            refs.push((RefKind::Head, "HEAD".into()));
        } else if let Some(name) = item.strip_prefix("tag: ") {
            refs.push((RefKind::Tag, name.trim_start_matches("refs/tags/").to_string()));
        } else if let Some(name) = item.strip_prefix("refs/heads/") {
            refs.push((RefKind::Branch, name.to_string()));
        } else if let Some(name) = item.strip_prefix("refs/remotes/") {
            if !name.ends_with("/HEAD") {
                refs.push((RefKind::Remote, name.to_string()));
            }
        }
    }
    refs
}

// --------------------------------------------------------------------------- //
// Dépôt
// --------------------------------------------------------------------------- //

#[derive(Clone, Debug)]
pub struct Repo {
    pub root: PathBuf,
    pub git_dir: PathBuf,
    pub worktree_of: Option<PathBuf>,
}

const LOG_FORMAT: &str = "%H%x00%P%x00%an%x00%at%x00%D%x00%s%x1e";

fn parse_commit_record(rec: &str) -> Option<Commit> {
    let rec = rec.trim_matches('\n');
    let p: Vec<&str> = rec.split('\0').collect();
    (p.len() >= 6).then(|| Commit {
        sha: p[0].to_string(),
        parents: p[1].split_whitespace().map(String::from).collect(),
        author: p[2].to_string(),
        date: p[3].parse().unwrap_or(0),
        refs: parse_decorations(p[4]),
        subject: p[5].to_string(),
    })
}

impl Repo {
    pub fn discover(path: &Path) -> Option<Repo> {
        let out = run_t(path, &["rev-parse", "--show-toplevel", "--absolute-git-dir"], None, Duration::from_secs(10)).ok()?;
        if out.code != 0 {
            return None;
        }
        let s = text(&out.stdout);
        let mut lines = s.lines();
        let root = PathBuf::from(lines.next()?);
        let git_dir = PathBuf::from(lines.next()?);
        let worktree_of = crate::git::worktree::detect_main_repo(&root).map(|p| p.canonicalize().unwrap_or(p));
        Some(Repo { root, git_dir, worktree_of })
    }

    fn git(&self, args: &[&str]) -> GitResult<String> {
        self.git_t(args, DEFAULT_TIMEOUT)
    }

    fn git_t(&self, args: &[&str], timeout: Duration) -> GitResult<String> {
        check(run_t(&self.root, args, None, timeout)?, args.first().copied().unwrap_or("git"))
    }

    fn git_input_t(&self, args: &[&str], input: &str, timeout: Duration) -> GitResult<String> {
        check(run_t(&self.root, args, Some(input.as_bytes()), timeout)?, args.first().copied().unwrap_or("git"))
    }

    pub fn status(&self) -> GitResult<Status> {
        let out = run_t(
            &self.root,
            &["status", "--porcelain=v2", "--branch", "--show-stash", "-z", "--untracked-files=all"],
            None,
            Duration::from_secs(60),
        )?;
        if out.code != 0 {
            return Err(text(&out.stderr).trim().to_string());
        }
        let mut st = parse_status(&out.stdout);
        // Préparer les compteurs et l'ordre hors du fil de l'interface.
        st.total();
        st.change(st.conflicts.len() + st.staged.len());
        st.operation = self.operation();
        st.remotes = self.remotes();
        if let Ok(refs) = run(&self.root, &["for-each-ref", "--format=%(objectname) %(refname)"], None) {
            let mut h = DefaultHasher::new();
            refs.stdout.hash(&mut h);
            st.refs_sig = h.finish();
        }
        Ok(st)
    }

    fn operation(&self) -> Option<String> {
        let g = &self.git_dir;
        let exists = |name: &str| g.join(name).exists();
        if exists("rebase-merge") || exists("rebase-apply") {
            Some("rebase".into())
        } else if exists("MERGE_HEAD") {
            Some("merge".into())
        } else if exists("CHERRY_PICK_HEAD") {
            Some("cherry-pick".into())
        } else if exists("REVERT_HEAD") {
            Some("revert".into())
        } else {
            None
        }
    }

    pub fn remotes(&self) -> Vec<String> {
        self.git(&["remote"]).map(|s| s.split_whitespace().map(String::from).collect()).unwrap_or_default()
    }

    fn has_head(&self) -> bool {
        run(&self.root, &["rev-parse", "--verify", "-q", "HEAD"], None).map(|o| o.code == 0).unwrap_or(false)
    }

    // -- index ---------------------------------------------------------------- //

    pub fn stage(&self, paths: &[String]) -> GitResult<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut args = vec!["add", "-A", "--"];
        args.extend(paths.iter().map(String::as_str));
        self.git(&args).map(|_| ())
    }

    pub fn unstage(&self, paths: &[String]) -> GitResult<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut args: Vec<&str> = if self.has_head() { vec!["reset", "-q", "HEAD", "--"] } else { vec!["rm", "--cached", "-r", "-q", "--"] };
        args.extend(paths.iter().map(String::as_str));
        self.git(&args).map(|_| ())
    }

    pub fn stage_all(&self) -> GitResult<()> {
        self.git(&["add", "-A"]).map(|_| ())
    }

    pub fn unstage_all(&self) -> GitResult<()> {
        if self.has_head() { self.git(&["reset", "-q"]) } else { self.git(&["rm", "--cached", "-r", "-q", "."]) }.map(|_| ())
    }

    pub fn discard(&self, changes: &[Change]) -> GitResult<()> {
        let tracked: Vec<&str> = changes.iter().filter(|c| c.group == Group::Unstaged).map(|c| c.path.as_str()).collect();
        let untracked: Vec<&str> = changes.iter().filter(|c| c.group == Group::Untracked).map(|c| c.path.as_str()).collect();
        // Un chemin explicite autorise git clean à supprimer un dossier même
        // sans -d. Contrôler tout le lot avant la première modification.
        for &path in tracked.iter().chain(&untracked) {
            match self.root.join(path).symlink_metadata() {
                Ok(info) if info.is_dir() => {
                    return Err(i18n::trf("Annulation refusée, « {path} » est un dossier. Actualise le dépôt.", &[("path", path)]));
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => {} // un fichier suivi supprimé peut être restauré
            }
        }
        if !tracked.is_empty() {
            let mut args = vec!["checkout", "--"];
            args.extend(tracked);
            self.git(&args)?;
        }
        if !untracked.is_empty() {
            let mut args = vec!["clean", "-f", "-q", "--"];
            args.extend(untracked);
            self.git(&args)?;
        }
        Ok(())
    }

    // -- commit ---------------------------------------------------------------- //

    pub fn commit(&self, message: &str, amend: bool, stage_all: bool) -> GitResult<String> {
        if stage_all {
            self.stage_all()?;
        }
        let mut args = vec!["commit", "--cleanup=strip"];
        if amend {
            args.push("--amend");
        }
        if !message.trim().is_empty() {
            args.extend(["-F", "-"]);
            self.git_input_t(&args, message, Duration::from_secs(300))
        } else if amend {
            args.push("--no-edit");
            self.git_t(&args, Duration::from_secs(300))
        } else {
            Err(i18n::tr("Le message de commit est vide.").into())
        }
    }

    pub fn recent_subjects(&self, count: usize) -> Vec<String> {
        if !self.has_head() {
            return Vec::new();
        }
        self.git(&["log", &format!("-n{count}"), "--format=%s"])
            .map(|s| s.lines().filter(|l| !l.is_empty()).map(String::from).collect())
            .unwrap_or_default()
    }

    // -- réseau ---------------------------------------------------------------- //

    pub fn fetch(&self) -> GitResult<String> {
        self.git_t(&["fetch", "--all", "--prune"], NETWORK_TIMEOUT)
    }

    pub fn pull(&self) -> GitResult<String> {
        self.git_t(&["pull"], NETWORK_TIMEOUT)
    }

    pub fn push(&self) -> GitResult<String> {
        let st = self.status()?;
        let Some(branch) = st.branch.clone() else {
            return Err(i18n::tr("HEAD détachée : place-toi sur une branche avant de pousser.").into());
        };
        if st.upstream.is_some() {
            return self.git_t(&["push"], NETWORK_TIMEOUT);
        }
        let remotes = self.remotes();
        let remote = if remotes.iter().any(|r| r == "origin") { Some("origin".to_string()) } else { remotes.first().cloned() };
        let Some(remote) = remote else {
            return Err(i18n::tr("Aucun dépôt distant configuré (git remote add origin <url>).").into());
        };
        // Référence complète : un nom comme `+wip` serait sinon lu comme la poussée forcée de `wip`.
        let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
        self.git_t(&["push", "-u", "--", &remote, &refspec], NETWORK_TIMEOUT)
    }

    pub fn sync(&self) -> GitResult<String> {
        let mut st = self.status()?;
        if st.upstream.is_some() && st.behind > 0 {
            self.pull()?;
            st = self.status()?;
        }
        if st.upstream.is_none() || st.ahead > 0 {
            self.push()?;
        }
        Ok(String::new())
    }

    pub fn stash(&self) -> GitResult<String> {
        self.git(&["stash", "push", "--include-untracked"])
    }

    pub fn stash_pop(&self) -> GitResult<String> {
        self.git(&["stash", "pop"])
    }

    // -- branches ------------------------------------------------------------ //

    pub fn branches(&self) -> GitResult<Vec<Branch>> {
        // Le nom vient de `refname` sans `refs/heads/` (ou `refs/remotes/`) : `refname:short`
        // donnerait `heads/v1.0` pour une branche qui a le nom d'une étiquette.
        let fmt = "--format=%(refname)%00%(HEAD)%00%(upstream:short)%00%(committerdate:unix)%00%(contents:subject)%00%(worktreepath)";
        let out = self.git(&["for-each-ref", "--sort=-committerdate", fmt, "refs/heads", "refs/remotes"])?;
        let merged: Vec<String> = if self.has_head() {
            self.git(&["for-each-ref", "--merged=HEAD", "--format=%(refname)", "refs/heads"])
                .map(|s| s.split_whitespace().map(String::from).collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut result = Vec::new();
        for line in out.lines() {
            let p: Vec<&str> = line.split('\0').collect();
            if p.len() < 5 || (p[0].starts_with("refs/remotes/") && p[0].ends_with("/HEAD")) {
                continue;
            }
            let (name, remote) = match (p[0].strip_prefix("refs/heads/"), p[0].strip_prefix("refs/remotes/")) {
                (Some(local), _) => (local, false),
                (None, Some(remote)) => (remote, true),
                (None, None) => continue,
            };
            result.push(Branch {
                name: name.to_string(),
                remote,
                current: p[1] == "*",
                upstream: (!p[2].is_empty()).then(|| p[2].to_string()),
                merged: merged.iter().any(|m| m == p[0]),
                date: p[3].parse().unwrap_or(0),
                subject: p[4].to_string(),
                worktree_path: p.get(5).filter(|s| !s.is_empty()).map(PathBuf::from),
            });
        }
        result.sort_by_key(|b| (b.remote, !b.current));
        Ok(result)
    }

    /// Branches locales, les plus récentes d'abord (voir [`parse_local_branches`]).
    pub fn local_branches(&self) -> GitResult<Vec<LocalBranch>> {
        let fmt = format!("--format={LOCAL_BRANCHES_FORMAT}");
        let out = self.git(&["for-each-ref", "--sort=-committerdate", &fmt, "refs/heads"])?;
        Ok(parse_local_branches(&out, Some(&self.root)))
    }

    // Les noms de branche passent après `--` : une branche créée par `git update-ref` peut
    // s'appeler `--orphan=x`, que git lirait sinon comme une option.
    pub fn switch(&self, name: &str) -> GitResult<String> {
        self.git(&["switch", "--", name])
    }

    pub fn switch_remote(&self, remote_branch: &str) -> GitResult<String> {
        let local = remote_branch.split_once('/').map(|(_, b)| b).unwrap_or(remote_branch);
        let exists = run(&self.root, &["rev-parse", "--verify", "-q", &format!("refs/heads/{local}")], None)
            .map(|o| o.code == 0)
            .unwrap_or(false);
        // `-c` et `--track` prennent leur valeur telle quelle ; git refuse un nom invalide.
        if exists { self.git(&["switch", "--", local]) } else { self.git(&["switch", "-c", local, "--track", remote_branch]) }
    }

    pub fn create_branch(&self, name: &str) -> GitResult<String> {
        self.git(&["switch", "-c", name])
    }

    pub fn delete_branch(&self, name: &str) -> GitResult<String> {
        self.git(&["branch", "-d", "--", name])
    }

    /// Fusionne la branche locale `name`, ou la branche distante `name` (`origin/x`) si `remote`.
    /// Référence complète : une étiquette du même nom passerait sinon avant la branche.
    pub fn merge(&self, name: &str, remote: bool) -> GitResult<String> {
        let full = if remote { format!("refs/remotes/{name}") } else { format!("refs/heads/{name}") };
        self.git_t(&["merge", "--no-edit", "--", &full], Duration::from_secs(120))
    }

    pub fn abort_operation(&self, op: &str) -> GitResult<String> {
        self.git(&[op, "--abort"])
    }

    pub fn continue_operation(&self, op: &str) -> GitResult<String> {
        self.git_t(&["-c", "core.editor=true", op, "--continue"], Duration::from_secs(120))
    }

    // -- historique ---------------------------------------------------------- //

    pub fn log(&self, limit: usize, all_branches: bool) -> Vec<Commit> {
        let max = format!("--max-count={limit}");
        let fmt = format!("--format={LOG_FORMAT}");
        let mut args = vec!["log", "--topo-order", &max, "--decorate=full", &fmt];
        if all_branches {
            args.extend(["--branches", "--remotes", "--tags", "HEAD"]);
        } else {
            args.extend(["HEAD", "@{upstream}"]);
        }
        args.push("--");
        let mut out = run_t(&self.root, &args, None, Duration::from_secs(60));
        if !all_branches && out.as_ref().map(|o| o.code != 0).unwrap_or(true) {
            let base = vec!["log", "--topo-order", &max, "--decorate=full", &fmt, "HEAD", "--"];
            out = run_t(&self.root, &base, None, Duration::from_secs(60));
        }
        let Ok(out) = out else { return Vec::new() };
        if out.code != 0 {
            return Vec::new();
        }
        text(&out.stdout).split('\x1e').filter_map(parse_commit_record).collect()
    }

    /// Vérifie qu'un identifiant désigne bien un commit du dépôt et renvoie ses métadonnées.
    pub fn lookup_commit(&self, sha: &str) -> Option<Commit> {
        let spec = format!("{sha}^{{commit}}");
        let verify = run_t(&self.root, &["rev-parse", "--verify", "--quiet", &spec], None, Duration::from_secs(10)).ok()?;
        if verify.code != 0 {
            return None;
        }
        let full_sha = text(&verify.stdout).trim().to_string();
        if full_sha.is_empty() {
            return None;
        }
        let fmt = format!("--format={LOG_FORMAT}");
        let out = run_t(&self.root, &["log", "-1", "--decorate=full", &fmt, &full_sha, "--"], None, Duration::from_secs(10)).ok()?;
        if out.code != 0 {
            return None;
        }
        text(&out.stdout).split('\x1e').find_map(parse_commit_record)
    }

    // -- diffs --------------------------------------------------------------- //

    /// Un octet de plus permet à la vue de signaler la troncature.
    fn preview(&self, args: &[&str], limit: usize) -> GitResult<String> {
        let label = format!("git {}", args[0]);
        let out = run_command_limited(base_command(&self.root, args), None, DEFAULT_TIMEOUT, &label, limit as u64 + 1)?;
        if args.contains(&"--no-index") && out.code == 1 {
            return Ok(text(&out.stdout));
        }
        check(out, args[0])
    }

    pub fn diff_change(&self, change: &Change) -> GitResult<String> {
        if change.group == Group::Untracked {
            let full = self.root.join(&change.path);
            if let Ok(meta) = std::fs::symlink_metadata(&full) {
                let ft = meta.file_type();
                if !ft.is_file() && !ft.is_symlink() {
                    return Ok(format!("{}\n", i18n::tr("(aucune différence de contenu : changement de mode ou de type)")));
                }
                if ft.is_file() && meta.len() as usize > MAX_OUTPUT {
                    return Ok(format!(
                        "{}\n",
                        i18n::trf("Fichier non suivi trop volumineux pour l'aperçu ({size} Kio).", &[("size", &(meta.len() / 1024).to_string())])
                    ));
                }
            }
            let s = self.preview(&["diff", "--no-index", "--no-color", "--no-ext-diff", "--", "/dev/null", &change.path], MAX_OUTPUT)?;
            return Ok(if s.is_empty() { format!("{}\n", i18n::tr("(fichier vide)")) } else { limit(s) });
        }
        let mut args = vec!["diff", "--no-color", "--no-ext-diff", "-M"];
        if change.group == Group::Staged {
            args.push("--cached");
        }
        args.push("--");
        let paths = change.paths();
        args.extend(paths.iter().map(String::as_str));
        let s = self.preview(&args, MAX_OUTPUT)?;
        Ok(if s.is_empty() {
            format!("{}\n", i18n::tr("(aucune différence de contenu : changement de mode ou de type)"))
        } else {
            limit(s)
        })
    }

    pub fn show_commit(&self, sha: &str) -> GitResult<String> {
        let date_arg = format!("--date=format:{}", i18n::tr("%d/%m/%Y %H:%M"));
        // Libellés déjà alignés dans chaque langue (« Auteur  : » / « Author:  »).
        let fmt_arg = format!(
            "--format=commit %H%n{}%P%n{}%an <%ae>%n{}%ad%n%n%B",
            i18n::tr("Parents : "),
            i18n::tr("Auteur  : "),
            i18n::tr("Date    : ")
        );
        self.preview(&[
            "show",
            "--no-color",
            "--no-ext-diff",
            "-M",
            "--patch-with-stat",
            "--diff-merges=first-parent",
            &date_arg,
            &fmt_arg,
            sha,
            "--",
        ], MAX_OUTPUT)
        .map(limit)
    }

    pub fn diff_for_message(&self) -> GitResult<String> {
        let mut diff = self.preview(&["diff", "--cached", "--no-color", "--no-ext-diff", "--stat", "--patch"], 60_000)?;
        if diff.trim().is_empty() {
            let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--stat", "--patch"];
            if self.has_head() {
                args.push("HEAD");
            }
            diff = self.preview(&args, 60_000).unwrap_or_default();
            let untracked = self.preview(&["ls-files", "--others", "--exclude-standard"], 60_000).unwrap_or_default();
            if !untracked.trim().is_empty() {
                diff.push('\n');
                diff.push_str(i18n::tr("Nouveaux fichiers non suivis :"));
                diff.push('\n');
                diff.push_str(&untracked);
            }
        }
        if diff.len() > 60_000 {
            let mut cut = 60_000;
            while !diff.is_char_boundary(cut) {
                cut -= 1;
            }
            diff.truncate(cut);
            diff.push('\n');
            diff.push_str(i18n::tr("… (diff tronqué)"));
            diff.push('\n');
        }
        Ok(diff)
    }
}

/// Génère un message de commit via la commande configurée ou Claude Code (`claude -p`).
pub fn generate_commit_message(repo: &Repo, command: Option<&[String]>) -> GitResult<String> {
    let diff = repo.diff_for_message()?;
    if diff.trim().is_empty() {
        return Err(i18n::tr("Aucune modification à décrire.").into());
    }
    let subjects = repo.recent_subjects(12);
    let mut prompt = i18n::commit_prompt().to_string();
    if subjects.is_empty() {
        prompt.push_str(i18n::tr("(aucun commit pour l'instant)"));
        prompt.push('\n');
    }
    for s in subjects {
        prompt.push_str(&format!("- {s}\n"));
    }
    let out = if let Some(argv) = command.filter(|a| !a.is_empty()) {
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]).current_dir(&repo.root);
        let payload = format!("{prompt}\n\n{diff}");
        run_command(cmd, Some(payload.as_bytes()), MESSAGE_TIMEOUT, &argv[0])?
    } else {
        let mut cmd = Command::new("claude");
        // `--tools` accepte plusieurs valeurs : il doit rester en dernier.
        cmd.args(["-p", "--model", "haiku", "--no-session-persistence", "--system-prompt", &prompt, "--tools", ""])
            .current_dir(&repo.root);
        run_command(cmd, Some(diff.as_bytes()), MESSAGE_TIMEOUT, "claude")?
    };
    if out.code != 0 {
        let err = text(if out.stderr.is_empty() { &out.stdout } else { &out.stderr });
        return Err(if err.trim().is_empty() { i18n::tr("La génération a échoué.").into() } else { err.trim().to_string() });
    }
    let mut msg = text(&out.stdout).trim().to_string();
    if msg.starts_with("```") {
        msg = msg.trim_matches('`').split_once('\n').map(|(_, rest)| rest.trim().to_string()).unwrap_or(msg);
    }
    Ok(msg)
}

pub fn claude_available() -> bool {
    crate::files::editor::in_path("claude")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_fixtures_local_branches_and_display() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/branches/cases.toml");
        let table: toml::Table = std::fs::read_to_string(path).unwrap().parse().unwrap();
        let cases = table["parse"].as_array().unwrap();
        assert!(cases.len() >= 5);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let got = parse_local_branches(case["output"].as_str().unwrap(), Some(Path::new(case["repo"].as_str().unwrap())));
            let expected: Vec<LocalBranch> = case["expected"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| LocalBranch {
                    name: e["name"].as_str().unwrap().to_string(),
                    current: e["current"].as_bool().unwrap(),
                    worktree_path: Some(e["worktree"].as_str().unwrap()).filter(|w| !w.is_empty()).map(PathBuf::from),
                    date: e["date"].as_integer().unwrap(),
                })
                .collect();
            assert_eq!(got, expected, "cas {name}");
        }
        for case in table["display"].as_array().unwrap() {
            let raw = case["raw"].as_str().unwrap();
            assert_eq!(display_ref(raw), case["shown"].as_str().unwrap(), "{raw:?}");
        }
    }

    #[test]
    fn parse_status_headers_and_entries() {
        let data = [
            "# branch.oid 0123456789abcdef",
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -1",
            "# stash 3",
            "1 M. N... 100644 100644 100644 aaa bbb src/lib.rs",
            "1 .M N... 100644 100644 100644 aaa bbb doc/notes.md",
            "1 AM N... 100644 100644 100644 aaa bbb fichier avec espaces & accents é.txt",
            "2 R. N... 100644 100644 100644 aaa bbb R100 nouveau.rs",
            "ancien.rs",
            "u UU N... 100644 100644 100644 100644 aaa bbb ccc conflit.rs",
            "? non_suivi.txt",
            "? A_tri.txt",
            "",
        ]
        .join("\0");

        let st = parse_status(data.as_bytes());
        assert_eq!(st.oid.as_deref(), Some("0123456789abcdef"));
        assert_eq!(st.branch.as_deref(), Some("main"));
        assert_eq!(st.upstream.as_deref(), Some("origin/main"));
        assert_eq!((st.ahead, st.behind, st.stash_count), (2, 1, 3));

        assert_eq!(st.staged.len(), 3);
        // Tri insensible à la casse : fichier..., nouveau.rs, src/lib.rs
        assert_eq!(st.staged[0].path, "fichier avec espaces & accents é.txt");
        assert_eq!(st.staged[0].code, 'A');
        assert_eq!(st.staged[1].path, "nouveau.rs");
        assert_eq!(st.staged[1].code, 'R');
        assert_eq!(st.staged[1].orig_path.as_deref(), Some("ancien.rs"));
        assert_eq!(st.staged[2].path, "src/lib.rs");
        assert_eq!(st.staged[2].code, 'M');

        assert_eq!(st.unstaged.len(), 2);
        assert_eq!(st.unstaged[0].path, "doc/notes.md");
        assert_eq!(st.unstaged[1].path, "fichier avec espaces & accents é.txt");

        assert_eq!(st.conflicts.len(), 1);
        assert_eq!(st.conflicts[0].path, "conflit.rs");
        assert_eq!(st.conflicts[0].group, Group::Conflict);

        assert_eq!(st.untracked.len(), 2);
        assert_eq!(st.untracked[0].path, "A_tri.txt");
        assert_eq!(st.untracked[1].path, "non_suivi.txt");
    }

    #[test]
    fn parse_status_initial_detached_and_malformed() {
        let data = [
            "# branch.oid (initial)",
            "# branch.head (detached)",
            "#",
            "#é",
            "?",
            "? ",
            "1 M",
            "1 M N... 100644 100644 100644 aaa bbb court.rs",
            "2 R",
            "u UU",
            "",
        ]
        .join("\0");

        let st = parse_status(data.as_bytes());
        assert_eq!(st.oid, None);
        assert_eq!(st.branch, None);
        assert!(!st.has_changes());
        assert_eq!(parse_status(b"").total(), 0);
    }

    #[test]
    fn parse_decorations_kinds() {
        let refs = parse_decorations(
            "HEAD -> refs/heads/main, tag: refs/tags/v1.0, refs/heads/dev, refs/remotes/origin/main, refs/remotes/origin/HEAD",
        );
        assert_eq!(
            refs,
            vec![
                (RefKind::Head, "main".into()),
                (RefKind::Tag, "v1.0".into()),
                (RefKind::Branch, "dev".into()),
                (RefKind::Remote, "origin/main".into()),
            ]
        );
        assert_eq!(parse_decorations("HEAD"), vec![(RefKind::Head, "HEAD".into())]);
        assert!(parse_decorations("").is_empty());
    }

    #[test]
    fn run_command_success_timeout_and_large_stdin() {
        // Commande rapide : git --version.
        let mut cmd = Command::new("git");
        cmd.arg("--version");
        let out = run_command(cmd, None, Duration::from_secs(5), "git --version").unwrap();
        assert_eq!(out.code, 0);
        assert!(text(&out.stdout).contains("git version"));

        // Délai dépassé : un sous-processus bloqué est tué rapidement.
        let start = Instant::now();
        let mut slow = Command::new("sleep");
        slow.arg("5");
        let err = run_command(slow, None, Duration::from_millis(200), "sleep").err().unwrap();
        assert!(err.contains("délai dépassé"), "erreur inattendue : {err}");
        assert!(start.elapsed() < Duration::from_secs(1), "délai trop long : {:?}", start.elapsed());

        // Entrée standard volumineuse (> 200 Kio) : ne bloque pas sur le tube.
        let payload = vec![b'x'; 256 * 1024];
        let cat = Command::new("cat");
        let out = run_command(cat, Some(&payload), Duration::from_secs(5), "cat").unwrap();
        assert_eq!(out.code, 0);
        assert_eq!(out.stdout.len(), payload.len());
        assert_eq!(out.stdout, payload);
    }

    #[test]
    fn literal_paths_and_bounded_preview() {
        let dir = std::env::temp_dir().join(format!("sidetty-git-literal-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        check(run(&dir, &["init", "-q"], None).unwrap(), "init").unwrap();
        let repo = Repo::discover(&dir).unwrap();
        let target = dir.join("*.txt");
        let other = dir.join("keep.txt");
        std::fs::write(&target, "selected\n").unwrap();
        std::fs::write(&other, "untouched\n").unwrap();
        repo.stage(&[]).unwrap();
        assert!(repo.status().unwrap().staged.is_empty());
        repo.stage(&["*.txt".into()]).unwrap();
        repo.unstage(&[]).unwrap();
        assert_eq!(repo.status().unwrap().staged.len(), 1);
        repo.stage(&["keep.txt".into()]).unwrap();
        std::fs::write(&target, "modified\n").unwrap();
        std::fs::write(&other, "important\n").unwrap();
        let selected = repo.status().unwrap().unstaged.into_iter().find(|c| c.path == "*.txt").unwrap();
        assert!(!repo.diff_change(&selected).unwrap().contains("important"));
        repo.discard(&[selected]).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "selected\n");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "important\n");
        repo.unstage(&["*.txt".into()]).unwrap();
        assert_eq!(repo.status().unwrap().staged.len(), 1);
        let extra = dir.join("extra.txt");
        std::fs::write(&extra, "extra\n").unwrap();
        let untracked = repo.status().unwrap().untracked.into_iter().find(|c| c.path == "*.txt").unwrap();
        repo.discard(&[untracked]).unwrap();
        assert!(!target.exists());
        assert!(extra.exists());
        let status = repo.status().unwrap();
        let mut batch = status.unstaged;
        batch.extend(status.untracked);
        std::fs::remove_file(&extra).unwrap();
        std::fs::create_dir(&extra).unwrap();
        let child = extra.join("keep");
        std::fs::write(&child, "new").unwrap();
        assert!(repo.discard(&batch).is_err());
        assert_eq!(std::fs::read_to_string(&child).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "important\n");
        std::fs::write(&other, vec![b'x'; 500_000]).unwrap();
        assert_eq!(repo.preview(&["diff"], 100).unwrap().len(), 101);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lookup_commit_verifies_commit_and_rejects_unknown_or_blob() {
        let dir = std::env::temp_dir().join(format!("sidetty-git-lookup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git_ok = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(&dir)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git_ok(&["init", "-q"]);
        std::fs::write(dir.join("a.txt"), "bonjour\n").unwrap();
        git_ok(&["add", "a.txt"]);
        git_ok(&["commit", "-q", "-m", "Premier commit"]);
        let full_sha = git_ok(&["rev-parse", "HEAD"]);
        let blob_sha = git_ok(&["rev-parse", "HEAD:a.txt"]);

        let repo = Repo::discover(&dir).unwrap();
        let by_short = repo.lookup_commit(&full_sha[..7]).expect("commit court attendu");
        assert_eq!(by_short.sha, full_sha);
        assert_eq!(by_short.subject, "Premier commit");
        assert_eq!(by_short.author, "Test");

        let by_full = repo.lookup_commit(&full_sha).expect("commit complet attendu");
        assert_eq!(by_full.sha, full_sha);

        assert!(repo.lookup_commit("0000000").is_none());
        assert!(repo.lookup_commit(&blob_sha).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn branches_report_worktree_path_and_discover_sets_worktree_of() {
        let base = std::env::temp_dir().join(format!("sidetty-git-wt-branch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let main_dir = base.join("acme-api");
        let wt_dir = base.join("acme-api.feat-wt");
        std::fs::create_dir_all(&main_dir).unwrap();
        let git_ok = |cwd: &Path, args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(cwd)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git_ok(&main_dir, &["init", "-b", "main", "-q"]);
        std::fs::write(main_dir.join("a.txt"), "ok\n").unwrap();
        git_ok(&main_dir, &["add", "a.txt"]);
        git_ok(&main_dir, &["commit", "-q", "-m", "init"]);
        git_ok(&main_dir, &["branch", "libre"]);
        git_ok(&main_dir, &["worktree", "add", "-q", "-b", "feat-wt", wt_dir.to_str().unwrap()]);

        let main_repo = Repo::discover(&main_dir).unwrap();
        let wt_repo = Repo::discover(&wt_dir).unwrap();
        assert_eq!(main_repo.worktree_of, None);
        assert_eq!(wt_repo.worktree_of, Some(main_dir.canonicalize().unwrap()));

        let branches = main_repo.branches().unwrap();
        let b_main = branches.iter().find(|b| b.name == "main").unwrap();
        let b_wt = branches.iter().find(|b| b.name == "feat-wt").unwrap();
        let b_free = branches.iter().find(|b| b.name == "libre").unwrap();
        assert!(b_main.current);
        assert!(!b_wt.current);
        assert_eq!(
            b_wt.worktree_path.as_ref().and_then(|p| p.canonicalize().ok()),
            Some(wt_dir.canonicalize().unwrap())
        );
        assert_eq!(b_free.worktree_path, None);

        let _ = std::fs::remove_dir_all(&base);
    }
}
