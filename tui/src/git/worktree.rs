//! Gestion des worktrees Git : détection du dépôt principal, analyse de
//! `git worktree list --porcelain`, dossier par défaut, construction des commandes
//! et exécution hors de l'interface via `git::run_t`.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::git::{self, GitResult, LocalBranch};
use crate::i18n;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub detached: bool,
    pub prunable: bool,
    pub bare: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddMode {
    /// Crée une nouvelle branche depuis `HEAD` : `worktree add -b <branche> <dossier>`.
    NewBranch,
    /// Ouvre une branche locale existante : `worktree add <dossier> <branche>`.
    ExistingLocal,
    /// Suit une branche distante `origin/x` : `worktree add --track -b x <dossier> origin/x`.
    Remote,
}

fn trim_trailing_slashes(s: &str) -> &str {
    if s == "/" {
        return "/";
    }
    let trimmed = s.trim_end_matches('/');
    if trimmed.is_empty() && s.starts_with('/') {
        "/"
    } else {
        trimmed
    }
}

/// Renvoie le dépôt principal si `(git_dir, common_dir)` décrit un worktree lié,
/// sinon `None`. Les deux chemins proviennent de
/// `git rev-parse --path-format=absolute --git-dir --git-common-dir`.
pub fn main_repo_of(git_dir: &str, common_dir: &str) -> Option<PathBuf> {
    let gd = trim_trailing_slashes(git_dir.trim());
    let cd = trim_trailing_slashes(common_dir.trim());
    if gd.is_empty() || cd.is_empty() || gd == cd {
        return None;
    }
    let common = Path::new(cd);
    if common.file_name() == Some(OsStr::new(".git")) {
        common
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
    } else {
        Some(common.to_path_buf())
    }
}

/// Analyse la sortie de `git rev-parse --path-format=absolute --git-dir --git-common-dir`.
pub fn main_repo_from_rev_parse(output: &str) -> Option<PathBuf> {
    let mut lines = output.lines().map(|l| l.trim_end_matches('\r'));
    let git_dir = lines.next()?;
    let common_dir = lines.next()?;
    main_repo_of(git_dir, common_dir)
}

/// Analyse la sortie de `git worktree list --porcelain`.
pub fn parse_porcelain(output: &str) -> Vec<Worktree> {
    let mut result = Vec::new();
    let mut current: Option<Worktree> = None;

    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if let Some(wt) = current.take() {
                result.push(wt);
            }
            continue;
        }
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(wt) = current.take() {
                result.push(wt);
            }
            current = Some(Worktree {
                path: PathBuf::from(path),
                head: None,
                branch: None,
                detached: false,
                prunable: false,
                bare: false,
            });
            continue;
        }
        let Some(wt) = current.as_mut() else {
            continue;
        };
        if let Some(sha) = line.strip_prefix("HEAD ") {
            wt.head = Some(sha.to_string());
        } else if let Some(refname) = line.strip_prefix("branch ") {
            wt.branch = Some(refname.strip_prefix("refs/heads/").unwrap_or(refname).to_string());
        } else if line == "detached" {
            wt.detached = true;
        } else if line == "bare" {
            wt.bare = true;
        } else if line == "prunable" || line.starts_with("prunable ") {
            wt.prunable = true;
        }
    }
    if let Some(wt) = current.take() {
        result.push(wt);
    }
    result
}

/// Calcule le dossier par défaut d'un worktree : `<parent>/<nom>.<branche avec / remplacés par ->`.
pub fn default_folder(main_repo: &Path, branch: &str) -> PathBuf {
    let raw = main_repo.to_string_lossy();
    let clean = Path::new(trim_trailing_slashes(&raw));
    let name = clean.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let safe_branch = branch.replace('/', "-");
    let folder_name = if safe_branch.is_empty() {
        name.to_string()
    } else {
        format!("{name}.{safe_branch}")
    };
    match clean.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(folder_name),
        _ => PathBuf::from(folder_name),
    }
}

/// Construit les arguments git pour `git worktree add` selon les trois cas de la spécification.
/// Dossier et branche passent après `--` : une branche nommée `--orphan` (possible avec
/// `git update-ref`) n'est pas lue comme une option ; git ouvre alors un worktree détaché.
pub fn add_argv(branch: &str, folder: &Path, mode: AddMode) -> Vec<String> {
    let folder_s = folder.to_string_lossy().into_owned();
    match mode {
        AddMode::NewBranch => vec!["worktree".into(), "add".into(), "-b".into(), branch.into(), "--".into(), folder_s],
        AddMode::ExistingLocal => vec!["worktree".into(), "add".into(), "--".into(), folder_s, branch.into()],
        AddMode::Remote => {
            let local = branch.split_once('/').map(|(_, x)| x).unwrap_or(branch);
            vec![
                "worktree".into(),
                "add".into(),
                "--track".into(),
                "-b".into(),
                local.into(),
                "--".into(),
                folder_s,
                branch.into(),
            ]
        }
    }
}

/// Construit les arguments git pour `git worktree remove` (sans `--force`).
pub fn remove_argv(folder: &Path) -> Vec<String> {
    vec!["worktree".into(), "remove".into(), "--".into(), folder.to_string_lossy().into_owned()]
}

/// Détermine le mode d'ajout (`NewBranch`, `ExistingLocal` ou `Remote`) selon les branches connues.
pub fn resolve_add_mode(branch: &str, local_branches: &[&str], remote_branches: &[&str]) -> AddMode {
    if local_branches.contains(&branch) {
        AddMode::ExistingLocal
    } else if remote_branches.contains(&branch) {
        AddMode::Remote
    } else {
        AddMode::NewBranch
    }
}

/// Nom de branche utilisé pour le dossier par défaut (`origin/feat/x` → `feat/x` en mode distant).
pub fn folder_branch_name(branch: &str, mode: AddMode) -> &str {
    match mode {
        AddMode::Remote => branch.split_once('/').map(|(_, x)| x).unwrap_or(branch),
        AddMode::NewBranch | AddMode::ExistingLocal => branch,
    }
}

/// Position où insérer un worktree de `main_repo` : juste après `main_repo` et ses
/// autres worktrees déjà groupés à la suite, sans modifier l'ordre des projets existants.
pub fn insert_index(projects: &[(PathBuf, Option<PathBuf>)], main_repo: &Path) -> usize {
    let Some(main_idx) = projects.iter().position(|(path, _)| path == main_repo) else {
        return projects.len();
    };
    let mut pos = main_idx + 1;
    while pos < projects.len() && projects[pos].1.as_deref() == Some(main_repo) {
        pos += 1;
    }
    pos
}

/// Ligne de la liste des projets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectRow {
    /// Le projet d'indice donné.
    Project(usize),
    /// Ligne « worktrees (n) » sous un dépôt qui en a au moins deux : un clic les déroule.
    Worktrees { main: PathBuf, count: usize, expanded: bool },
    /// Ligne « branches (n) » sous un dépôt qui a au moins deux branches locales.
    Branches { main: PathBuf, count: usize, expanded: bool },
    /// Une branche locale du dépôt `main`, quand ses branches sont dépliées.
    Branch { main: PathBuf, name: String },
}

/// Lignes de la liste des projets : chaque dépôt, suivi de ses worktrees. À partir de deux
/// worktrees, ils sont regroupés sous une ligne repliable, dépliée si le dépôt est dans
/// `expanded`. Un worktree dont le dépôt n'est pas ouvert reste un projet ordinaire. Viennent
/// ensuite les branches locales du dépôt (`branches`, dans l'ordre donné), à partir de deux, sous
/// une ligne repliable dépliée si le dépôt est dans `expanded_branches`. Même calcul dans
/// `gtk/sidetty/git/worktree.py` (`tests/fixtures/branches/cases.toml`).
pub fn project_rows<'a>(
    projects: &[(&Path, Option<&Path>)],
    expanded: &[PathBuf],
    branches: impl Fn(usize) -> &'a [LocalBranch],
    expanded_branches: &[PathBuf],
) -> Vec<ProjectRow> {
    let mut rows = Vec::with_capacity(projects.len() + 1);
    for (i, kids) in project_groups(projects) {
        let path = projects[i].0;
        rows.push(ProjectRow::Project(i));
        let show_kids = kids.len() < 2 || expanded.iter().any(|p| p == path);
        if kids.len() >= 2 {
            rows.push(ProjectRow::Worktrees { main: path.to_owned(), count: kids.len(), expanded: show_kids });
        }
        if show_kids {
            rows.extend(kids.into_iter().map(ProjectRow::Project));
        }
        // Aucun nom de branche copié pour les groupes repliés.
        let items = branches(i);
        if items.len() >= 2 {
            let open = expanded_branches.iter().any(|p| p == path);
            rows.push(ProjectRow::Branches { main: path.to_owned(), count: items.len(), expanded: open });
            if open {
                rows.extend(items.iter().map(|b| ProjectRow::Branch { main: path.to_owned(), name: b.name.clone() }));
            }
        }
    }
    rows
}

/// Indexe les worktrees une seule fois pour toute la liste, dans l'ordre des projets.
fn project_groups(projects: &[(&Path, Option<&Path>)]) -> Vec<(usize, Vec<usize>)> {
    let mut children: HashMap<&Path, Vec<usize>> = projects.iter().map(|&(path, _)| (path, Vec::new())).collect();
    let mut roots = Vec::with_capacity(projects.len());
    for (i, &(_, parent)) in projects.iter().enumerate() {
        if let Some(group) = parent.and_then(|main| children.get_mut(main)) {
            group.push(i);
        } else {
            roots.push(i);
        }
    }
    roots.into_iter().map(|i| (i, children.remove(projects[i].0).unwrap_or_default())).collect()
}

/// Projets du rail (barre latérale rétractée) : un worktree dont le dépôt est ouvert n'y a pas
/// de ligne à lui (son initiale serait celle du dépôt), il compte avec son dépôt. Chaque élément :
/// le projet affiché, suivi des worktrees qu'il représente.
pub fn rail_groups(projects: &[(&Path, Option<&Path>)]) -> Vec<Vec<usize>> {
    project_groups(projects)
        .into_iter()
        .map(|(i, kids)| std::iter::once(i).chain(kids).collect())
        .collect()
}

/// Filtre la sortie de `list_worktrees` pour « Ouvrir un worktree » : retire le dépôt nu,
/// le dépôt principal et les worktrees déjà ouverts, tout en gardant les entrées `prunable`.
pub fn filter_openable_worktrees(worktrees: Vec<Worktree>, main_repo: &Path, open_paths: &[PathBuf]) -> Vec<Worktree> {
    let norm = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let main_norm = norm(main_repo);
    let open_norm: Vec<PathBuf> = open_paths.iter().map(|p| norm(p)).collect();
    worktrees
        .into_iter()
        .filter(|wt| {
            if wt.bare {
                return false;
            }
            let p = norm(&wt.path);
            p != main_norm && !open_norm.contains(&p)
        })
        .collect()
}

fn check_output(out: git::Output, what: &str) -> GitResult<String> {
    if out.code == 0 {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let raw = if out.stderr.is_empty() { &out.stdout } else { &out.stderr };
        let msg = String::from_utf8_lossy(raw).trim().to_string();
        Err(if msg.is_empty() {
            i18n::trf("git {what} a échoué (code {code}).", &[("what", what), ("code", &out.code.to_string())])
        } else {
            msg
        })
    }
}

/// Détecte si `path` est un worktree lié et renvoie le dossier de son dépôt principal.
pub fn detect_main_repo(path: &Path) -> Option<PathBuf> {
    let out = git::run_t(
        path,
        &["rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir"],
        None,
        Duration::from_secs(10),
    )
    .ok()?;
    if out.code != 0 {
        return None;
    }
    main_repo_from_rev_parse(&String::from_utf8_lossy(&out.stdout))
}

/// Liste les worktrees du dépôt `repo_path` via `git worktree list --porcelain`.
pub fn list_worktrees(repo_path: &Path) -> GitResult<Vec<Worktree>> {
    let out = git::run_t(repo_path, &["worktree", "list", "--porcelain"], None, Duration::from_secs(15))?;
    let text = check_output(out, "worktree")?;
    Ok(parse_porcelain(&text))
}

/// Worktrees liés du dépôt principal `root` (dossiers existants, chemins canoniques), pour les
/// afficher sous leur dépôt même quand ils ont été créés hors de sidetty (par un agent, en
/// ligne de commande). Sans dossier `worktrees` dans `git_dir`, git n'est pas lancé. `None` si
/// git échoue : on ne conclut alors rien.
pub fn linked_worktrees(root: &Path, git_dir: &Path) -> Option<Vec<PathBuf>> {
    if !git_dir.join("worktrees").is_dir() {
        return Some(Vec::new());
    }
    let main = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let list = list_worktrees(root).ok()?;
    Some(
        list.into_iter()
            .filter(|wt| !wt.bare && !wt.prunable && wt.path.is_dir())
            .map(|wt| wt.path.canonicalize().unwrap_or(wt.path))
            .filter(|p| *p != main)
            .collect(),
    )
}

/// Compare les worktrees trouvés (`found`) aux projets ouverts : renvoie ceux à ajouter sous
/// `main_repo` (ni déjà ouverts, ni retirés de la liste par l'utilisateur, `hidden`) et les
/// projets worktrees de `main_repo` qui n'existent plus (absents de `found` et du disque).
pub fn sync_worktrees(
    main_repo: &Path,
    found: &[PathBuf],
    projects: &[(PathBuf, Option<PathBuf>)],
    hidden: &[PathBuf],
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let add = found
        .iter()
        .filter(|p| !projects.iter().any(|(path, _)| path == *p) && !hidden.contains(p))
        .cloned()
        .collect();
    let gone = projects
        .iter()
        .filter(|(path, of)| of.as_deref() == Some(main_repo) && !found.contains(path) && !path.exists())
        .map(|(path, _)| path.clone())
        .collect();
    (add, gone)
}

/// Crée un worktree via `git worktree add` et renvoie la sortie d'erreur git en cas d'échec. Une
/// « nouvelle » branche qui existe déjà (fenêtre validée avant d'avoir lu la liste des branches)
/// est ouverte telle quelle au lieu d'échouer.
pub fn add_worktree(repo_path: &Path, branch: &str, folder: &Path, mode: AddMode) -> GitResult<String> {
    let exists = || {
        git::run(repo_path, &["rev-parse", "--verify", "-q", &format!("refs/heads/{branch}")], None).is_ok_and(|o| o.code == 0)
    };
    let mode = if mode == AddMode::NewBranch && exists() { AddMode::ExistingLocal } else { mode };
    let argv = add_argv(branch, folder, mode);
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let out = git::run_t(repo_path, &refs, None, Duration::from_secs(30))?;
    check_output(out, "worktree")
}

/// Supprime un worktree depuis le dépôt principal (sans `--force`).
pub fn remove_worktree(main_repo_path: &Path, folder: &Path) -> GitResult<String> {
    let argv = remove_argv(folder);
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let out = git::run_t(main_repo_path, &refs, None, Duration::from_secs(30))?;
    check_output(out, "worktree")
}

/// Erreur de `git worktree add` / `remove` reconnue : son genre et la valeur extraite du message
/// (chemin ou nom de branche, vide s'il n'y en a pas). Messages anglais et français de git ;
/// `None` pour un message inconnu, affiché tel quel. Cas partagés : `tests/fixtures/worktrees/errors.toml`.
pub fn classify_error(raw: &str) -> Option<(&'static str, String)> {
    fn quoted_after(text: &str, markers: &[&str]) -> Option<String> {
        markers.iter().find_map(|m| {
            let i = text.find(m)?;
            Some(text[i + m.len()..].split('\'').next().unwrap_or("").to_string())
        })
    }
    fn quoted_before(text: &str, markers: &[&str]) -> Option<String> {
        markers.iter().find_map(|m| {
            let head = &text[..text.find(m)?];
            Some(head[head.rfind('\'')? + 1..].to_string())
        })
    }
    if let Some(v) = quoted_after(raw, &["already used by worktree at '", "already checked out at '"]) {
        return Some(("branch-in-use", v));
    }
    // Avant « dossier existant » : « a branch named 'x' already exists » finit pareil.
    if let Some(v) = quoted_after(raw, &["a branch named '", "Une branche nommée '"]) {
        return Some(("branch-exists", v));
    }
    if let Some(v) = quoted_before(raw, &["' is not a valid branch name", "' n'est pas un nom de branche valide"]) {
        return Some(("invalid-branch-name", v));
    }
    if let Some(v) = quoted_before(raw, &["' already exists", "' existe déjà"]) {
        return Some(("folder-exists", v));
    }
    for m in ["invalid reference: ", "référence invalide : "] {
        if let Some(i) = raw.find(m) {
            return Some(("invalid-reference", raw[i + m.len()..].lines().next().unwrap_or("").trim().to_string()));
        }
    }
    if raw.contains("contains modified or untracked files") || raw.contains("contient des fichiers modifiés ou non-suivis") {
        return Some(("dirty", String::new()));
    }
    if raw.contains("cannot remove a locked working tree") || raw.contains("impossible de supprimer un arbre de travail verrouillé") {
        return Some(("locked", String::new()));
    }
    None
}

/// Texte d'erreur à montrer : l'explication en clair et ce qu'il faut faire, puis le message brut
/// de git ; le message brut seul si l'erreur n'est pas reconnue.
pub fn error_body(raw: &str) -> String {
    let Some((kind, value)) = classify_error(raw) else { return raw.to_string() };
    let text = match kind {
        "branch-in-use" => i18n::trf(
            "Cette branche est déjà ouverte dans un autre worktree : {path}. Ouvre-le avec « Projet : ouvrir un worktree… ».",
            &[("path", &crate::util::shorten_home(Path::new(&value)))],
        ),
        "folder-exists" => i18n::trf("Le dossier {path} existe déjà. Choisis un autre dossier.", &[("path", &value)]),
        "branch-exists" => i18n::trf(
            "Une branche « {name} » existe déjà. Choisis un autre nom, ou sélectionne cette branche dans la liste.",
            &[("name", &value)],
        ),
        "invalid-branch-name" => i18n::trf(
            "« {name} » n'est pas un nom de branche valide : évite les espaces et les caractères ~ ^ : ? * [ \\.",
            &[("name", &value)],
        ),
        "invalid-reference" => i18n::trf("Branche introuvable : {name}.", &[("name", &value)]),
        "dirty" => i18n::tr(
            "Ce worktree contient des fichiers modifiés ou nouveaux. Commite-les ou annule-les, puis recommence : rien n'a été supprimé.",
        )
        .to_string(),
        "locked" => i18n::tr("Ce worktree est verrouillé. Déverrouille-le avec « git worktree unlock », puis recommence.").to_string(),
        _ => return raw.to_string(),
    };
    format!("{text}\n\n{}\n{raw}", i18n::tr("Message de Git :"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::fs;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("sidetty-wt-test-{}-{}-{n}", std::process::id(), tag));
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

    fn run_git_ok(cwd: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    #[derive(Deserialize)]
    struct ExpectedWorktree {
        path: String,
        head: Option<String>,
        branch: Option<String>,
        detached: bool,
        prunable: bool,
        bare: bool,
    }

    #[derive(Deserialize)]
    struct ExpectedFile {
        rev_parse_main: Option<String>,
        rev_parse_linked: Option<String>,
        porcelain_real: Vec<ExpectedWorktree>,
        porcelain_bare: Vec<ExpectedWorktree>,
    }

    #[test]
    fn shared_fixtures_errors() {
        let raw = fs::read_to_string(fixtures_dir().join("errors.toml")).expect("errors.toml manquant");
        let table: toml::Table = raw.parse().expect("errors.toml invalide");
        let cases = table["case"].as_array().unwrap();
        assert!(cases.len() >= 10);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let stderr = case["stderr"].as_str().unwrap();
            let expected = case.get("kind").map(|k| (k.as_str().unwrap(), case["value"].as_str().unwrap().to_string()));
            assert_eq!(classify_error(stderr), expected, "cas {name}");
            let body = error_body(stderr);
            if expected.is_some() {
                assert!(body.ends_with(stderr) && body.len() > stderr.len(), "cas {name} : explication attendue");
            } else {
                assert_eq!(body, stderr, "cas {name}");
            }
        }
    }

    fn fixtures_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("worktrees")
    }

    fn to_worktrees(items: Vec<ExpectedWorktree>) -> Vec<Worktree> {
        items
            .into_iter()
            .map(|w| Worktree {
                path: PathBuf::from(w.path),
                head: w.head,
                branch: w.branch,
                detached: w.detached,
                prunable: w.prunable,
                bare: w.bare,
            })
            .collect()
    }

    #[test]
    fn shared_worktree_fixtures() {
        let dir = fixtures_dir();
        let exp: ExpectedFile = serde_json::from_str(&fs::read_to_string(dir.join("expected.json")).unwrap()).unwrap();

        let rp_main = fs::read_to_string(dir.join("rev-parse-main.txt")).unwrap();
        assert_eq!(main_repo_from_rev_parse(&rp_main), exp.rev_parse_main.map(PathBuf::from));

        let rp_linked = fs::read_to_string(dir.join("rev-parse-linked.txt")).unwrap();
        assert_eq!(main_repo_from_rev_parse(&rp_linked), exp.rev_parse_linked.map(PathBuf::from));

        let porc_real = fs::read_to_string(dir.join("porcelain-real.txt")).unwrap();
        assert_eq!(parse_porcelain(&porc_real), to_worktrees(exp.porcelain_real));

        let porc_bare = fs::read_to_string(dir.join("porcelain-bare.txt")).unwrap();
        assert_eq!(parse_porcelain(&porc_bare), to_worktrees(exp.porcelain_bare));
    }

    #[test]
    fn default_folder_and_argv() {
        assert_eq!(
            default_folder(Path::new("/srv/acme-api"), "feat/auth"),
            PathBuf::from("/srv/acme-api.feat-auth")
        );
        assert_eq!(
            default_folder(Path::new("/srv/acme-api/"), "fix/a/b"),
            PathBuf::from("/srv/acme-api.fix-a-b")
        );
        assert_eq!(
            add_argv("feat/auth", Path::new("/srv/acme-api.feat-auth"), AddMode::NewBranch),
            vec!["worktree", "add", "-b", "feat/auth", "--", "/srv/acme-api.feat-auth"]
        );
        assert_eq!(
            add_argv("dev", Path::new("/srv/acme-api.dev"), AddMode::ExistingLocal),
            vec!["worktree", "add", "--", "/srv/acme-api.dev", "dev"]
        );
        assert_eq!(
            add_argv("origin/feat/login", Path::new("/srv/acme-api.feat-login"), AddMode::Remote),
            vec!["worktree", "add", "--track", "-b", "feat/login", "--", "/srv/acme-api.feat-login", "origin/feat/login"]
        );
        let rem = remove_argv(Path::new("/srv/acme-api.dev"));
        assert_eq!(rem, vec!["worktree", "remove", "--", "/srv/acme-api.dev"]);
        assert!(!rem.iter().any(|a| a == "--force" || a == "-f"));
    }

    #[test]
    fn shared_fixtures_branch_rows() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/branches/cases.toml");
        let table: toml::Table = fs::read_to_string(path).unwrap().parse().unwrap();
        let paths = |v: &toml::Value| -> Vec<PathBuf> {
            v.as_array().unwrap().iter().map(|p| PathBuf::from(p.as_str().unwrap())).collect()
        };
        let cases = table["rows"].as_array().unwrap();
        assert!(cases.len() >= 4);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let projects: Vec<(PathBuf, Option<PathBuf>)> = case["projects"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| {
                    let pair = pair.as_array().unwrap();
                    let of = pair[1].as_str().unwrap();
                    (PathBuf::from(pair[0].as_str().unwrap()), (!of.is_empty()).then(|| PathBuf::from(of)))
                })
                .collect();
            let branches: HashMap<PathBuf, Vec<LocalBranch>> = case["branches"]
                .as_table()
                .unwrap()
                .iter()
                .map(|(k, v)| {
                    let items = v.as_array().unwrap().iter().map(|name| LocalBranch {
                        name: name.as_str().unwrap().into(), current: false, worktree_path: None, date: 0,
                    }).collect();
                    (PathBuf::from(k), items)
                })
                .collect();
            let refs: Vec<_> = projects.iter().map(|(path, of)| (path.as_path(), of.as_deref())).collect();
            let items = |i: usize| branches.get(refs[i].0).map(Vec::as_slice).unwrap_or_default();
            let got: Vec<String> = project_rows(&refs, &paths(&case["expanded"]), items, &paths(&case["expanded_branches"]))
                .into_iter()
                .map(|row| match row {
                    ProjectRow::Project(i) => format!("project|{i}"),
                    ProjectRow::Worktrees { main, count, expanded } => format!("worktrees|{}|{count}|{expanded}", main.display()),
                    ProjectRow::Branches { main, count, expanded } => format!("branches|{}|{count}|{expanded}", main.display()),
                    ProjectRow::Branch { main, name } => format!("branch|{}|{name}", main.display()),
                })
                .collect();
            let expected: Vec<String> = case["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    let r = r.as_array().unwrap();
                    match r[0].as_str().unwrap() {
                        "project" => format!("project|{}", r[1].as_integer().unwrap()),
                        "branch" => format!("branch|{}|{}", r[1].as_str().unwrap(), r[2].as_str().unwrap()),
                        kind => format!("{kind}|{}|{}|{}", r[1].as_str().unwrap(), r[2].as_integer().unwrap(), r[3].as_bool().unwrap()),
                    }
                })
                .collect();
            assert_eq!(got, expected, "cas {name}");
        }
    }

    /// Vrai dépôt : branches dont le nom ressemble à une option ou à du shell (pas d'espace dans un
    /// nom de branche ; un shell remplacerait `${IFS}` par un espace).
    #[test]
    fn hostile_branch_names_are_never_options_nor_shell() {
        let tmp = TempDir::new("hostile");
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("acme-api");
        fs::create_dir_all(&root).unwrap();
        run_git_ok(&root, &["init", "-q", "-b", "main"]);
        fs::write(root.join("README.md"), "# demo\n").unwrap();
        run_git_ok(&root, &["add", "."]);
        run_git_ok(&root, &["commit", "-q", "-m", "init"]);
        let names = ["--orphan=evil", "-x", "x`touch${IFS}PWNED`", "a|touch${IFS}PWNED2", "y$(touch${IFS}PWNED3)", "feat/login"];
        for name in names {
            run_git_ok(&root, &["update-ref", &format!("refs/heads/{name}"), "HEAD"]);
        }
        let repo = git::Repo::discover(&root).unwrap();
        let current = || {
            let out = Command::new("git").args(["branch", "--show-current"]).current_dir(&root).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let local_names = || -> Vec<String> {
            let out = Command::new("git").args(["branch", "--format=%(refname:short)"]).current_dir(&root).output().unwrap();
            String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
        };

        // Liste : tous les noms tels quels, la branche du dossier marquée, celle d'un worktree aussi.
        run_git_ok(&root, &["worktree", "add", "-q", &base.join("acme-api.feat-login").to_string_lossy(), "feat/login"]);
        let listed = repo.local_branches().unwrap();
        assert_eq!(listed.len(), names.len() + 1);
        assert!(listed.iter().any(|b| b.name == "main" && b.current && b.worktree_path.is_none()));
        let login = listed.iter().find(|b| b.name == "feat/login").unwrap();
        assert_eq!(login.worktree_path.as_ref().map(|p| p.canonicalize().unwrap()), Some(base.join("acme-api.feat-login")));
        run_git_ok(&root, &["worktree", "remove", &base.join("acme-api.feat-login").to_string_lossy()]);

        // Bascule : le nom est une branche, jamais une option ; aucune commande shell n'est lancée.
        repo.switch("--orphan=evil").unwrap();
        assert_eq!(current(), "--orphan=evil");
        assert!(root.join("README.md").exists(), "pas de branche orpheline vidée");
        assert!(!local_names().iter().any(|n| n == "evil"));
        repo.switch("-x").unwrap();
        assert_eq!(current(), "-x");
        repo.switch("y$(touch${IFS}PWNED3)").unwrap();
        assert_eq!(current(), "y$(touch${IFS}PWNED3)");
        repo.switch("main").unwrap();
        repo.delete_branch("-x").unwrap();
        assert!(!local_names().iter().any(|n| n == "-x"));
        repo.merge("a|touch${IFS}PWNED2", false).unwrap();

        // Worktree d'une branche en tiret : détaché sur son commit, sans branche « evil ».
        let folder = base.join("acme-api.--orphan=evil");
        add_worktree(&root, "--orphan=evil", &folder, AddMode::ExistingLocal).unwrap();
        assert!(folder.join("README.md").exists());
        assert!(!local_names().iter().any(|n| n == "evil"));
        remove_worktree(&root, &folder).unwrap();
        assert!(!folder.exists());

        // « Nouvelle » branche qui existe déjà (fenêtre validée avant la liste) : ouverte telle quelle.
        let folder = base.join("acme-api.feat-login");
        add_worktree(&root, "feat/login", &folder, AddMode::NewBranch).unwrap();
        let out = Command::new("git").args(["branch", "--show-current"]).current_dir(&folder).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "feat/login");

        let pwned: Vec<_> = walk_names(&base).into_iter().filter(|n| n.starts_with("PWNED")).collect();
        assert!(pwned.is_empty(), "commande shell lancée : {pwned:?}");
    }

    /// Fusion et poussée par référence complète : ni l'étiquette du même nom, ni `+wip` lu comme
    /// la poussée forcée de `wip`.
    #[test]
    fn merge_and_push_use_full_refs() {
        let tmp = TempDir::new("fullrefs");
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("acme-api");
        let remote = base.join("acme-api.git");
        fs::create_dir_all(&root).unwrap();
        run_git_ok(&base, &["init", "-q", "--bare", &remote.to_string_lossy()]);
        run_git_ok(&root, &["init", "-q", "-b", "main"]);
        run_git_ok(&root, &["remote", "add", "origin", &remote.to_string_lossy()]);
        let commit_file = |name: &str| {
            fs::write(root.join(name), "demo\n").unwrap();
            run_git_ok(&root, &["add", "."]);
            run_git_ok(&root, &["commit", "-q", "-m", name]);
        };
        let rev = |r: &str, cwd: &Path| {
            let out = Command::new("git").args(["rev-parse", "--verify", "-q", r]).current_dir(cwd).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        commit_file("README.md");
        // Branche `v1.0` et étiquette `v1.0` sur deux commits différents.
        run_git_ok(&root, &["switch", "-q", "-c", "v1.0"]);
        commit_file("branch.txt");
        run_git_ok(&root, &["switch", "-q", "-c", "other", "main"]);
        commit_file("tag.txt");
        run_git_ok(&root, &["tag", "v1.0"]);
        run_git_ok(&root, &["switch", "-q", "main"]);
        let repo = git::Repo::discover(&root).unwrap();
        // Nom tel que le donne la liste de la carte Git (pas `heads/v1.0`).
        let listed = repo.branches().unwrap();
        let branch = listed.iter().find(|b| !b.remote && b.name.ends_with("v1.0")).unwrap();
        assert_eq!(branch.name, "v1.0");
        repo.merge(&branch.name, branch.remote).unwrap();
        assert!(root.join("branch.txt").exists() && !root.join("tag.txt").exists(), "étiquette fusionnée à la place de la branche");

        // `wip` déjà poussée ; `+wip`, sans branche suivie, ne doit pas l'écraser.
        run_git_ok(&root, &["push", "-q", "origin", "refs/heads/other:refs/heads/wip"]);
        run_git_ok(&root, &["branch", "wip", "main"]);
        run_git_ok(&root, &["switch", "-q", "-c", "+wip"]);
        commit_file("plus.txt");
        repo.push().unwrap();
        assert_eq!(rev("refs/heads/wip", &remote), rev("other", &root), "`wip` distante écrasée");
        assert_eq!(rev("refs/heads/+wip", &remote), rev("HEAD", &root));
        assert_eq!(rev("@{upstream}", &root), rev("refs/remotes/origin/+wip", &root));
    }

    fn walk_names(dir: &Path) -> Vec<String> {
        let mut names = Vec::new();
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            names.push(entry.file_name().to_string_lossy().into_owned());
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                names.extend(walk_names(&entry.path()));
            }
        }
        names
    }

    #[test]
    fn end_to_end_create_list_and_remove_worktrees() {
        let tmp = TempDir::new("e2e");
        let base = tmp.path();
        let origin = base.join("origin.git");
        let main_repo = base.join("acme-api");
        fs::create_dir(&origin).unwrap();
        fs::create_dir(&main_repo).unwrap();

        run_git_ok(&origin, &["init", "--bare", "-q"]);
        run_git_ok(&main_repo, &["init", "-b", "main", "-q"]);
        fs::write(main_repo.join("README.md"), "# acme\n").unwrap();
        run_git_ok(&main_repo, &["add", "README.md"]);
        run_git_ok(&main_repo, &["commit", "-q", "-m", "init"]);
        run_git_ok(&main_repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
        run_git_ok(&main_repo, &["push", "-q", "-u", "origin", "main"]);

        // Branche locale existante (non active).
        run_git_ok(&main_repo, &["branch", "local-feat"]);

        // Branche distante uniquement (`origin/feat/remote-x`).
        run_git_ok(&main_repo, &["checkout", "-q", "-b", "feat/remote-x"]);
        fs::write(main_repo.join("remote.txt"), "r\n").unwrap();
        run_git_ok(&main_repo, &["add", "remote.txt"]);
        run_git_ok(&main_repo, &["commit", "-q", "-m", "remote work"]);
        run_git_ok(&main_repo, &["push", "-q", "origin", "feat/remote-x"]);
        run_git_ok(&main_repo, &["checkout", "-q", "main"]);
        run_git_ok(&main_repo, &["branch", "-D", "-q", "feat/remote-x"]);

        let main_canon = main_repo.canonicalize().unwrap();
        assert_eq!(detect_main_repo(&main_repo), None);

        // 1. Nouvelle branche.
        let wt_new = default_folder(&main_repo, "feat/new-ui");
        add_worktree(&main_repo, "feat/new-ui", &wt_new, AddMode::NewBranch).unwrap();
        assert_eq!(detect_main_repo(&wt_new), Some(main_canon.clone()));

        // 2. Branche locale existante.
        let wt_local = default_folder(&main_repo, "local-feat");
        add_worktree(&main_repo, "local-feat", &wt_local, AddMode::ExistingLocal).unwrap();
        assert_eq!(detect_main_repo(&wt_local), Some(main_canon.clone()));

        // 3. Branche distante.
        let wt_remote = default_folder(&main_repo, "feat/remote-x");
        add_worktree(&main_repo, "origin/feat/remote-x", &wt_remote, AddMode::Remote).unwrap();
        assert_eq!(detect_main_repo(&wt_remote), Some(main_canon.clone()));

        // Liste complète : dépôt principal + 3 worktrees liés.
        let list = list_worktrees(&main_repo).unwrap();
        let branches: Vec<Option<&str>> = list.iter().map(|w| w.branch.as_deref()).collect();
        assert_eq!(list.len(), 4);
        assert!(branches.contains(&Some("main")));
        assert!(branches.contains(&Some("feat/new-ui")));
        assert!(branches.contains(&Some("local-feat")));
        assert!(branches.contains(&Some("feat/remote-x")));

        // Découverte des worktrees liés (ceux créés hors de sidetty, par exemple par un agent).
        let git_dir = main_repo.join(".git");
        let linked = linked_worktrees(&main_repo, &git_dir).unwrap();
        assert_eq!(linked.len(), 3);
        for wt in [&wt_new, &wt_local, &wt_remote] {
            assert!(linked.contains(&wt.canonicalize().unwrap()));
        }
        assert!(!linked.contains(&main_canon));

        // Refus de suppression quand le worktree contient des modifications.
        fs::write(wt_new.join("README.md"), "# modifié\n").unwrap();
        let err = remove_worktree(&main_repo, &wt_new).unwrap_err();
        assert!(!err.is_empty());
        assert!(wt_new.exists());

        // Suppression propre d'un worktree non modifié.
        remove_worktree(&main_repo, &wt_local).unwrap();
        assert!(!wt_local.exists());
        remove_worktree(&main_repo, &wt_remote).unwrap();
        assert!(!wt_remote.exists());

        // Nettoyage puis suppression du premier worktree.
        fs::write(wt_new.join("README.md"), "# acme\n").unwrap();
        remove_worktree(&main_repo, &wt_new).unwrap();
        assert!(!wt_new.exists());

        let after = list_worktrees(&main_repo).unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].branch.as_deref(), Some("main"));
        assert_eq!(linked_worktrees(&main_repo, &git_dir), Some(Vec::new()));
    }

    #[test]
    fn project_rows_group_two_or_more_worktrees() {
        let p = |s: &str| PathBuf::from(format!("/tmp/{s}"));
        let projects = vec![
            (p("acme-api"), None),
            (p("acme-api-a"), Some(p("acme-api"))),
            (p("acme-api-b"), Some(p("acme-api"))),
            (p("billing-worker"), None),
            (p("billing-worker-x"), Some(p("billing-worker"))),
            (p("orphan-wt"), Some(p("closed-repo"))),
        ];
        let projects: Vec<_> = projects.iter().map(|(path, of)| (path.as_path(), of.as_deref())).collect();
        let group = |expanded| ProjectRow::Worktrees { main: p("acme-api"), count: 2, expanded };
        // Replié : la ligne de groupe remplace les deux worktrees ; un seul worktree reste affiché.
        assert_eq!(
            project_rows(&projects, &[], |_| &[], &[]),
            vec![
                ProjectRow::Project(0),
                group(false),
                ProjectRow::Project(3),
                ProjectRow::Project(4),
                ProjectRow::Project(5),
            ]
        );
        // Déplié : les worktrees suivent la ligne de groupe.
        assert_eq!(
            project_rows(&projects, &[p("acme-api")], |_| &[], &[]),
            vec![
                ProjectRow::Project(0),
                group(true),
                ProjectRow::Project(1),
                ProjectRow::Project(2),
                ProjectRow::Project(3),
                ProjectRow::Project(4),
                ProjectRow::Project(5),
            ]
        );
        // Rail : une ligne par dépôt, worktrees compris (déplié ou non) ; l'orphelin garde la sienne.
        assert_eq!(rail_groups(&projects), vec![vec![0, 1, 2], vec![3, 4], vec![5]]);
    }

    #[test]
    fn sync_worktrees_adds_new_and_reports_vanished() {
        let tmp = TempDir::new("sync");
        let main = tmp.path().join("acme-api");
        let kept = tmp.path().join("acme-api-kept");
        let fresh = tmp.path().join("acme-api-agent");
        let dismissed = tmp.path().join("acme-api-dismissed");
        let vanished = tmp.path().join("acme-api-vanished");
        let other = tmp.path().join("billing-worker-wt");
        for dir in [&main, &kept, &fresh, &dismissed] {
            fs::create_dir(dir).unwrap();
        }
        let projects = vec![
            (main.clone(), None),
            (kept.clone(), Some(main.clone())),
            (vanished.clone(), Some(main.clone())),
            (other.clone(), Some(tmp.path().join("billing-worker"))),
        ];
        let found = vec![kept.clone(), fresh.clone(), dismissed.clone()];
        let (add, gone) = sync_worktrees(&main, &found, &projects, &[dismissed.clone()]);
        assert_eq!(add, vec![fresh]);
        assert_eq!(gone, vec![vanished]);
    }

    #[test]
    fn insert_index_and_mode_and_filter_helpers() {
        let main = PathBuf::from("/srv/acme-api");
        let other = PathBuf::from("/srv/billing-worker");
        let wt1 = PathBuf::from("/srv/acme-api.feat-a");
        let wt2 = PathBuf::from("/srv/acme-api.feat-b");

        // Insère juste après le dépôt principal et ses autres worktrees, sans déplacer les autres projets.
        let list = vec![
            (main.clone(), None),
            (wt1.clone(), Some(main.clone())),
            (other.clone(), None),
        ];
        assert_eq!(insert_index(&list, &main), 2);
        // Dépôt principal non ouvert → en fin de liste.
        assert_eq!(insert_index(&[(other.clone(), None)], &main), 1);

        assert_eq!(resolve_add_mode("main", &["main", "dev"], &["origin/main"]), AddMode::ExistingLocal);
        assert_eq!(resolve_add_mode("origin/feat/x", &["main"], &["origin/feat/x"]), AddMode::Remote);
        assert_eq!(resolve_add_mode("feat/new", &["main"], &["origin/main"]), AddMode::NewBranch);

        assert_eq!(folder_branch_name("origin/feat/x", AddMode::Remote), "feat/x");
        assert_eq!(folder_branch_name("feat/new", AddMode::NewBranch), "feat/new");

        // Filtrage des worktrees ouvrables : exclut le principal, les bare et les ouverts, garde prunable.
        let wts = vec![
            Worktree { path: main.clone(), head: None, branch: Some("main".into()), detached: false, prunable: false, bare: false },
            Worktree { path: wt1.clone(), head: None, branch: Some("feat-a".into()), detached: false, prunable: false, bare: false },
            Worktree { path: wt2.clone(), head: None, branch: Some("feat-b".into()), detached: false, prunable: false, bare: false },
            Worktree {
                path: PathBuf::from("/srv/acme-api.gone"),
                head: None,
                branch: Some("gone".into()),
                detached: false,
                prunable: true,
                bare: false,
            },
            Worktree {
                path: PathBuf::from("/srv/acme-api.git"),
                head: None,
                branch: None,
                detached: false,
                prunable: false,
                bare: true,
            },
        ];
        let openable = filter_openable_worktrees(wts, &main, &[main.clone(), wt1.clone()]);
        assert_eq!(openable.len(), 2);
        assert_eq!(openable[0].path, wt2);
        assert!(openable[1].prunable);
    }
}
