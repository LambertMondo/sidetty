//! Accès à git par sa ligne de commande. Toutes les fonctions sont bloquantes :
//! l'application les appelle depuis des threads.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub type GitResult<T> = Result<T, String>;

const MAX_OUTPUT: usize = 3_000_000;

fn base_command(cwd: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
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
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Nouvelle session sans terminal de contrôle : ssh ou gpg ne peuvent pas
    // écrire dans l'interface ni y attendre un mot de passe.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd
}

pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub fn run(cwd: &Path, args: &[&str], input: Option<&[u8]>) -> GitResult<Output> {
    let mut cmd = base_command(cwd, args);
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = cmd.spawn().map_err(|e| format!("Impossible de lancer git : {e}"))?;
    if let Some(data) = input {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(data);
        }
    }
    let out = child.wait_with_output().map_err(|e| format!("git : {e}"))?;
    Ok(Output { code: out.status.code().unwrap_or(-1), stdout: out.stdout, stderr: out.stderr })
}

fn text(data: &[u8]) -> String {
    String::from_utf8_lossy(data).into_owned()
}

fn check(out: Output, what: &str) -> GitResult<String> {
    if out.code == 0 {
        Ok(text(&out.stdout))
    } else {
        let msg = text(if out.stderr.is_empty() { &out.stdout } else { &out.stderr }).trim().to_string();
        Err(if msg.is_empty() { format!("git {what} a échoué (code {}).", out.code) } else { msg })
    }
}

fn limit(mut s: String) -> String {
    if s.len() > MAX_OUTPUT {
        let mut cut = MAX_OUTPUT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n… (diff tronqué : trop volumineux)\n");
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
            (Group::Conflict, _) => "en conflit",
            (_, 'M') => "modifié",
            (_, 'A') => "ajouté",
            (_, 'D') => "supprimé",
            (_, 'R') => "renommé",
            (_, 'C') => "copié",
            (_, 'T') => "type modifié",
            (_, 'U') => "non suivi",
            _ => "modifié",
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
}

impl Status {
    pub fn has_changes(&self) -> bool {
        !(self.staged.is_empty() && self.unstaged.is_empty() && self.untracked.is_empty() && self.conflicts.is_empty())
    }

    pub fn total(&self) -> usize {
        let mut paths: Vec<&str> = self
            .staged
            .iter()
            .chain(&self.unstaged)
            .chain(&self.untracked)
            .chain(&self.conflicts)
            .map(|c| c.path.as_str())
            .collect();
        paths.sort_unstable();
        paths.dedup();
        paths.len()
    }

    /// Modifications non indexées et fichiers non suivis, triés ensemble.
    pub fn working_changes(&self) -> Vec<Change> {
        let mut v: Vec<Change> = self.unstaged.iter().chain(&self.untracked).cloned().collect();
        v.sort_by_key(|c| c.path.to_lowercase());
        v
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
                let body = &rec[2..];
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
            b'?' => st.untracked.push(Change { path: rec[2..].to_string(), code: 'U', group: Group::Untracked, orig_path: None }),
            _ => {}
        }
    }
    for group in [&mut st.staged, &mut st.unstaged, &mut st.untracked, &mut st.conflicts] {
        group.sort_by_key(|c| c.path.to_lowercase());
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
}

impl Repo {
    pub fn discover(path: &Path) -> Option<Repo> {
        let out = run(path, &["rev-parse", "--show-toplevel", "--absolute-git-dir"], None).ok()?;
        if out.code != 0 {
            return None;
        }
        let s = text(&out.stdout);
        let mut lines = s.lines();
        Some(Repo { root: PathBuf::from(lines.next()?), git_dir: PathBuf::from(lines.next()?) })
    }

    fn git(&self, args: &[&str]) -> GitResult<String> {
        check(run(&self.root, args, None)?, args.first().copied().unwrap_or("git"))
    }

    fn git_input(&self, args: &[&str], input: &str) -> GitResult<String> {
        check(run(&self.root, args, Some(input.as_bytes()))?, args.first().copied().unwrap_or("git"))
    }

    pub fn status(&self) -> GitResult<Status> {
        let out = run(
            &self.root,
            &["status", "--porcelain=v2", "--branch", "--show-stash", "-z", "--untracked-files=all"],
            None,
        )?;
        if out.code != 0 {
            return Err(text(&out.stderr).trim().to_string());
        }
        let mut st = parse_status(&out.stdout);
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
        let mut args = vec!["add", "-A", "--"];
        args.extend(paths.iter().map(String::as_str));
        self.git(&args).map(|_| ())
    }

    pub fn unstage(&self, paths: &[String]) -> GitResult<()> {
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
            self.git_input(&args, message)
        } else if amend {
            args.push("--no-edit");
            self.git(&args)
        } else {
            Err("Le message de commit est vide.".into())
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
        self.git(&["fetch", "--all", "--prune"])
    }

    pub fn pull(&self) -> GitResult<String> {
        self.git(&["pull"])
    }

    pub fn push(&self) -> GitResult<String> {
        let st = self.status()?;
        let Some(branch) = st.branch.clone() else {
            return Err("HEAD détachée : place-toi sur une branche avant de pousser.".into());
        };
        if st.upstream.is_some() {
            return self.git(&["push"]);
        }
        let remotes = self.remotes();
        let remote = if remotes.iter().any(|r| r == "origin") { Some("origin".to_string()) } else { remotes.first().cloned() };
        let Some(remote) = remote else {
            return Err("Aucun dépôt distant configuré (git remote add origin <url>).".into());
        };
        self.git(&["push", "-u", &remote, &branch])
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
        let fmt = "--format=%(refname)%00%(refname:short)%00%(HEAD)%00%(upstream:short)%00%(committerdate:unix)%00%(contents:subject)";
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
            if p.len() < 6 || (p[0].starts_with("refs/remotes/") && p[0].ends_with("/HEAD")) {
                continue;
            }
            result.push(Branch {
                name: p[1].to_string(),
                remote: p[0].starts_with("refs/remotes/"),
                current: p[2] == "*",
                upstream: (!p[3].is_empty()).then(|| p[3].to_string()),
                merged: merged.iter().any(|m| m == p[0]),
                date: p[4].parse().unwrap_or(0),
                subject: p[5].to_string(),
            });
        }
        result.sort_by_key(|b| (b.remote, !b.current));
        Ok(result)
    }

    pub fn switch(&self, name: &str) -> GitResult<String> {
        self.git(&["switch", name])
    }

    pub fn switch_remote(&self, remote_branch: &str) -> GitResult<String> {
        let local = remote_branch.split_once('/').map(|(_, b)| b).unwrap_or(remote_branch);
        let exists = run(&self.root, &["rev-parse", "--verify", "-q", &format!("refs/heads/{local}")], None)
            .map(|o| o.code == 0)
            .unwrap_or(false);
        if exists { self.git(&["switch", local]) } else { self.git(&["switch", "-c", local, "--track", remote_branch]) }
    }

    pub fn create_branch(&self, name: &str) -> GitResult<String> {
        self.git(&["switch", "-c", name])
    }

    pub fn delete_branch(&self, name: &str) -> GitResult<String> {
        self.git(&["branch", "-d", name])
    }

    pub fn merge(&self, name: &str) -> GitResult<String> {
        self.git(&["merge", "--no-edit", name])
    }

    pub fn abort_operation(&self, op: &str) -> GitResult<String> {
        self.git(&[op, "--abort"])
    }

    pub fn continue_operation(&self, op: &str) -> GitResult<String> {
        self.git(&["-c", "core.editor=true", op, "--continue"])
    }

    // -- historique ---------------------------------------------------------- //

    pub fn log(&self, limit: usize, all_branches: bool) -> Vec<Commit> {
        let max = format!("--max-count={limit}");
        let fmt = "--format=%H%x00%P%x00%an%x00%at%x00%D%x00%s%x1e";
        let mut args = vec!["log", "--topo-order", &max, "--decorate=full", fmt];
        if all_branches {
            args.extend(["--branches", "--remotes", "--tags", "HEAD"]);
        } else {
            args.extend(["HEAD", "@{upstream}"]);
        }
        args.push("--");
        let mut out = run(&self.root, &args, None);
        if !all_branches && out.as_ref().map(|o| o.code != 0).unwrap_or(true) {
            let base = vec!["log", "--topo-order", &max, "--decorate=full", fmt, "HEAD", "--"];
            out = run(&self.root, &base, None);
        }
        let Ok(out) = out else { return Vec::new() };
        if out.code != 0 {
            return Vec::new();
        }
        text(&out.stdout)
            .split('\x1e')
            .filter_map(|rec| {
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
            })
            .collect()
    }

    // -- diffs --------------------------------------------------------------- //

    pub fn diff_change(&self, change: &Change) -> GitResult<String> {
        if change.group == Group::Untracked {
            let full = self.root.join(&change.path);
            let size = std::fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
            if size as usize > MAX_OUTPUT {
                return Ok(format!("Fichier non suivi trop volumineux pour l'aperçu ({} Kio).\n", size / 1024));
            }
            let out = run(&self.root, &["diff", "--no-index", "--no-color", "--", "/dev/null", &change.path], None)?;
            let s = text(&out.stdout);
            return Ok(if s.is_empty() { "(fichier vide)\n".into() } else { limit(s) });
        }
        let mut args = vec!["diff", "--no-color", "--no-ext-diff", "-M"];
        if change.group == Group::Staged {
            args.push("--cached");
        }
        args.push("--");
        let paths = change.paths();
        args.extend(paths.iter().map(String::as_str));
        let s = self.git(&args)?;
        Ok(if s.is_empty() { "(aucune différence de contenu : changement de mode ou de type)\n".into() } else { limit(s) })
    }

    pub fn show_commit(&self, sha: &str) -> GitResult<String> {
        self.git(&[
            "show",
            "--no-color",
            "--no-ext-diff",
            "-M",
            "--patch-with-stat",
            "--diff-merges=first-parent",
            "--date=format:%d/%m/%Y %H:%M",
            "--format=commit %H%nParents : %P%nAuteur  : %an <%ae>%nDate    : %ad%n%n%B",
            sha,
        ])
        .map(limit)
    }

    pub fn diff_for_message(&self) -> GitResult<String> {
        let mut diff = self.git(&["diff", "--cached", "--no-color", "--no-ext-diff", "--stat", "--patch"])?;
        if diff.trim().is_empty() {
            let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--stat", "--patch"];
            if self.has_head() {
                args.push("HEAD");
            }
            diff = self.git(&args).unwrap_or_default();
            let untracked = self.git(&["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
            if !untracked.trim().is_empty() {
                diff.push_str("\nNouveaux fichiers non suivis :\n");
                diff.push_str(&untracked);
            }
        }
        if diff.len() > 60_000 {
            let mut cut = 60_000;
            while !diff.is_char_boundary(cut) {
                cut -= 1;
            }
            diff.truncate(cut);
            diff.push_str("\n… (diff tronqué)\n");
        }
        Ok(diff)
    }
}

pub const COMMIT_PROMPT: &str = "Tu rédiges des messages de commit git. À partir du diff fourni, \
écris UN message de commit : une première ligne de résumé (72 caractères maximum, à l'impératif), \
puis, seulement si c'est utile, une ligne vide et quelques puces courtes qui expliquent le pourquoi. \
Respecte la langue et les conventions (préfixes feat:/fix:, portée, etc.) des derniers commits \
du dépôt listés ci-dessous. Réponds uniquement avec le message, sans guillemets ni bloc de code.\n\n\
Derniers commits du dépôt :\n";

/// Génère un message de commit avec Claude Code (`claude -p`, modèle Haiku, sans outils).
pub fn generate_commit_message(repo: &Repo) -> GitResult<String> {
    let diff = repo.diff_for_message()?;
    if diff.trim().is_empty() {
        return Err("Aucune modification à décrire.".into());
    }
    let subjects = repo.recent_subjects(12);
    let mut prompt = COMMIT_PROMPT.to_string();
    if subjects.is_empty() {
        prompt.push_str("(aucun commit pour l'instant)\n");
    }
    for s in subjects {
        prompt.push_str(&format!("- {s}\n"));
    }
    let mut cmd = Command::new("claude");
    // `--tools` accepte plusieurs valeurs : il doit rester en dernier.
    cmd.args(["-p", "--model", "haiku", "--no-session-persistence", "--system-prompt", &prompt, "--tools", ""])
        .current_dir(&repo.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("Impossible de lancer claude : {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(diff.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = text(if out.stderr.is_empty() { &out.stdout } else { &out.stderr });
        return Err(if err.trim().is_empty() { "La génération a échoué.".into() } else { err.trim().to_string() });
    }
    let mut msg = text(&out.stdout).trim().to_string();
    if msg.starts_with("```") {
        msg = msg.trim_matches('`').split_once('\n').map(|(_, rest)| rest.trim().to_string()).unwrap_or(msg);
    }
    Ok(msg)
}

pub fn claude_available() -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join("claude").is_file()))
        .unwrap_or(false)
}

#[allow(dead_code)]
pub fn wait(d: Duration) {
    std::thread::sleep(d);
}
