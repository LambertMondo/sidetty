//! Exploration des fichiers d'un projet : listage de dossiers, ensemble des
//! fichiers ignorés par git, recherche de documents Markdown et lecture d'aperçu.
//! Fonctions pures et testables, sans état d'interface.

pub mod editor;
pub mod fuzzy;
pub mod search;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::git::{self, Group, Status};
use crate::i18n;

pub const MAX_DIR_ENTRIES: usize = 2_000;
pub const MAX_MD_RESULTS: usize = 500;
pub const MAX_WALK_DEPTH: usize = 12;
pub const MAX_WALK_ENTRIES: usize = 50_000;
pub const MAX_PREVIEW_BYTES: u64 = 2 * 1024 * 1024;
pub const BINARY_PROBE_BYTES: usize = 8 * 1024;
pub const FRESH_SECS: i64 = 5 * 60;

const MD_EXTENSIONS: &[&str] = &["md", "markdown", "mdown", "mkd", "mdx"];
const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", ".venv", "venv", "__pycache__", "dist", "build"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntryItem {
    pub name: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
}

impl DirEntryItem {
    /// Un lien symbolique vers un dossier n'est jamais dépliable (pas de boucle ni de sortie du projet).
    pub fn can_expand(&self) -> bool {
        self.is_dir && !self.is_symlink
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirListing {
    pub entries: Vec<DirEntryItem>,
    pub truncated: usize,
    pub unreadable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdFile {
    pub rel_path: String,
    pub name: String,
    pub dir: String,
    pub mtime: i64,
    pub mtime_ns: i128,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub mtime_ns: i128,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewData {
    Text { text: String, is_markdown: bool, stamp: FileStamp },
    TooLarge { size: u64, message: String },
    Binary { message: String },
    Error { message: String },
}

/// Indique si le chemin porte une extension Markdown reconnue (sans tenir compte de la casse).
pub fn is_markdown_path(path: &str) -> bool {
    let ext = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("");
    MD_EXTENSIONS.iter().any(|candidate| ext.eq_ignore_ascii_case(candidate))
}

/// Chemin caché : un de ses dossiers, ou le fichier lui-même, a un nom qui commence par un point.
fn is_hidden_path(rel: &str) -> bool {
    rel.split('/').any(|part| part.starts_with('.'))
}

/// Fichier retenu par l'onglet Markdown : extension Markdown, hors dossiers et fichiers cachés
/// (skills et agents des outils d'IA dans `.agents/` ou `.claude/`, `.github/`…), qui restent
/// ouverts depuis l'onglet Fichiers. Même règle dans `gtk/sidetty/files/__init__.py`
/// (`tests/fixtures/md_groups/cases.toml`).
fn in_markdown_tab(rel: &str) -> bool {
    is_markdown_path(rel) && !is_hidden_path(rel)
}

fn system_time_to_ns(t: SystemTime) -> (i64, i128) {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => (d.as_secs() as i64, d.as_nanos() as i128),
        Err(e) => {
            let d = e.duration();
            (-(d.as_secs() as i64), -(d.as_nanos() as i128))
        }
    }
}

/// Empreinte légère (date de modification et taille) d'un fichier unique.
pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
    let (_, mtime_ns) = system_time_to_ns(mtime);
    Some(FileStamp { mtime_ns, size: meta.len() })
}

/// Formate une taille en Mio/Gio pour le message « fichier trop gros ».
pub fn format_size(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    if bytes as f64 >= GIB {
        let v = format!("{:.1}", bytes as f64 / GIB);
        i18n::trf("{n} Gio", &[("n", &v)])
    } else {
        let v = format!("{:.1}", bytes as f64 / MIB);
        i18n::trf("{n} Mio", &[("n", &v)])
    }
}

/// Liste le contenu direct de `project_root / rel_dir` (dossiers d'abord, casse ignorée, `.git` caché).
pub fn list_dir(project_root: &Path, rel_dir: &str) -> DirListing {
    let target = if rel_dir.is_empty() { project_root.to_path_buf() } else { project_root.join(rel_dir) };
    let Ok(rd) = fs::read_dir(&target) else {
        return DirListing { entries: Vec::new(), truncated: 0, unreadable: true };
    };
    let mut items = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let full = entry.path();
        let lmeta = match fs::symlink_metadata(&full) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let is_symlink = lmeta.file_type().is_symlink();
        let is_dir = if is_symlink {
            fs::metadata(&full).map(|m| m.is_dir()).unwrap_or(false)
        } else {
            lmeta.is_dir()
        };
        let rel_path = if rel_dir.is_empty() { name.clone() } else { format!("{rel_dir}/{name}") };
        items.push(DirEntryItem { name, rel_path, is_dir, is_symlink });
    }
    items.sort_by(|a, b| {
        (!a.is_dir)
            .cmp(&(!b.is_dir))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    let truncated = items.len().saturating_sub(MAX_DIR_ENTRIES);
    if truncated > 0 {
        items.truncate(MAX_DIR_ENTRIES);
    }
    DirListing { entries: items, truncated, unreadable: false }
}

/// Renvoie l'ensemble des chemins ignorés par git relativement à `project_root`.
pub fn git_ignored(project_root: &Path) -> HashSet<String> {
    let Ok(out) = git::run_t(
        project_root,
        &["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"],
        None,
        Duration::from_secs(15),
    ) else {
        return HashSet::new();
    };
    if out.code != 0 {
        return HashSet::new();
    }
    out.stdout
        .split(|b| *b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let s = String::from_utf8_lossy(part);
            s.trim_end_matches('/').to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Indique si `rel_path` (ou l'un de ses dossiers parents) figure dans l'ensemble des ignorés.
pub fn is_ignored(rel_path: &str, ignored: &HashSet<String>) -> bool {
    if ignored.is_empty() {
        return false;
    }
    let clean = rel_path.trim_end_matches('/');
    if ignored.contains(clean) {
        return true;
    }
    let mut rest = clean;
    while let Some(pos) = rest.rfind('/') {
        rest = &rest[..pos];
        if ignored.contains(rest) {
            return true;
        }
    }
    false
}

/// Priorité d'affichage de la lettre d'état git pour un fichier dans l'arborescence.
fn status_priority(group: Group) -> u8 {
    match group {
        Group::Conflict => 4,
        Group::Unstaged => 3,
        Group::Untracked => 2,
        Group::Staged => 1,
    }
}

/// Traduit les chemins du `Status` git (relatifs à la racine du dépôt) en chemins relatifs au projet.
/// Renvoie `(état par fichier, dossiers contenant au moins une modification)`.
pub fn git_status_maps(project_root: &Path, repo_root: &Path, status: &Status) -> (HashMap<String, (char, Group)>, HashSet<String>) {
    let mut files: HashMap<String, (char, Group)> = HashMap::new();
    let mut dirty_dirs: HashSet<String> = HashSet::new();

    let proj_canon = project_root.canonicalize().unwrap_or_else(|_| project_root.to_path_buf());
    let repo_canon = repo_root.canonicalize().unwrap_or_else(|_| repo_root.to_path_buf());
    let prefix = match proj_canon.strip_prefix(&repo_canon) {
        Ok(rel) if rel.as_os_str().is_empty() => String::new(),
        Ok(rel) => format!("{}/", rel.to_string_lossy().replace('\\', "/").trim_matches('/')),
        Err(_) => return (files, dirty_dirs),
    };

    let all_changes = status
        .conflicts
        .iter()
        .chain(&status.unstaged)
        .chain(&status.untracked)
        .chain(&status.staged);

    for change in all_changes {
        let rel = if prefix.is_empty() {
            change.path.as_str()
        } else if let Some(stripped) = change.path.strip_prefix(&prefix) {
            stripped
        } else {
            continue;
        };
        if rel.is_empty() {
            continue;
        }
        let replace = match files.get(rel) {
            Some((_, prev_group)) => status_priority(change.group) > status_priority(*prev_group),
            None => true,
        };
        if replace {
            files.insert(rel.to_string(), (change.code, change.group));
        }
        let mut parent = rel;
        while let Some(pos) = parent.rfind('/') {
            parent = &parent[..pos];
            dirty_dirs.insert(parent.to_string());
        }
    }
    (files, dirty_dirs)
}

/// Ligne de l'onglet Markdown : un dossier (avec ses fichiers, indices dans la liste), ou un
/// fichier d'un dossier ouvert.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdRow {
    Dir { dir: String, files: Vec<usize>, expanded: bool },
    File(usize),
}

impl MdRow {
    /// Clé stable de la ligne (sélection) : chemin du fichier, ou dossier suivi de `/`.
    pub fn key(&self, files: &[MdFile]) -> String {
        match self {
            MdRow::Dir { dir, .. } => format!("{dir}/"),
            MdRow::File(i) => files[*i].rel_path.clone(),
        }
    }
}

/// Fichiers Markdown groupés par dossier : racine du projet d'abord, puis les dossiers par ordre
/// alphabétique (sans tenir compte des majuscules) ; dans un dossier ouvert, les fichiers par
/// nom. Un dossier est ouvert s'il est dans `expanded`, ou s'il est le seul. Même calcul dans
/// `gtk/sidetty/files/__init__.py` (`tests/fixtures/md_groups/cases.toml`).
pub fn md_rows(files: &[MdFile], expanded: &HashSet<String>) -> Vec<MdRow> {
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, md) in files.iter().enumerate() {
        match groups.iter_mut().find(|(d, _)| *d == md.dir) {
            Some((_, list)) => list.push(i),
            None => groups.push((md.dir.clone(), vec![i])),
        }
    }
    groups.sort_by(|a, b| (!a.0.is_empty(), a.0.to_lowercase(), &a.0).cmp(&(!b.0.is_empty(), b.0.to_lowercase(), &b.0)));
    let single = groups.len() == 1;
    let mut rows = Vec::new();
    for (dir, mut list) in groups {
        list.sort_by(|&a, &b| (files[a].name.to_lowercase(), &files[a].name).cmp(&(files[b].name.to_lowercase(), &files[b].name)));
        let open = single || expanded.contains(&dir);
        rows.push(MdRow::Dir { dir, files: list.clone(), expanded: open });
        if open {
            rows.extend(list.into_iter().map(MdRow::File));
        }
    }
    rows
}

fn split_rel_dir_name(rel: &str) -> (String, String) {
    match rel.rfind('/') {
        Some(pos) => (rel[..pos].to_string(), rel[pos + 1..].to_string()),
        None => (String::new(), rel.to_string()),
    }
}

fn make_md_file(rel: String, mtime: SystemTime) -> MdFile {
    let (dir, name) = split_rel_dir_name(&rel);
    let (secs, ns) = system_time_to_ns(mtime);
    MdFile { rel_path: rel, name, dir, mtime: secs, mtime_ns: ns }
}

fn list_markdown_git(project_root: &Path) -> Option<Vec<MdFile>> {
    let out = git::run_t(
        project_root,
        &["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        None,
        Duration::from_secs(15),
    )
    .ok()?;
    if out.code != 0 {
        return None;
    }
    let mut results = Vec::new();
    let mut seen = HashSet::new();
    for part in out.stdout.split(|b| *b == 0) {
        if part.is_empty() {
            continue;
        }
        let rel = String::from_utf8_lossy(part).into_owned();
        if !in_markdown_tab(&rel) || !seen.insert(rel.clone()) {
            continue;
        }
        let full = project_root.join(&rel);
        let Ok(lmeta) = fs::symlink_metadata(&full) else {
            continue;
        };
        let meta = if lmeta.file_type().is_symlink() {
            // Lien symbolique non suivi : ignoré s'il pointe vers un dossier ou est cassé.
            let Ok(target) = fs::metadata(&full) else { continue };
            if !target.is_file() {
                continue;
            }
            target
        } else if lmeta.is_file() {
            lmeta
        } else {
            continue;
        };
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        results.push(make_md_file(rel, mtime));
    }
    Some(results)
}

fn list_markdown_walk(project_root: &Path) -> Vec<MdFile> {
    let mut results = Vec::new();
    let mut visited = 0usize;
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(project_root.to_path_buf(), String::new(), 0)];

    while let Some((dir_path, rel_dir, depth)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir_path) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            if visited > MAX_WALK_ENTRIES {
                return results;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let full = entry.path();
            let Ok(lmeta) = fs::symlink_metadata(&full) else {
                continue;
            };
            if lmeta.file_type().is_symlink() {
                continue;
            }
            let rel = if rel_dir.is_empty() { name.clone() } else { format!("{rel_dir}/{name}") };
            if lmeta.is_dir() {
                if SKIP_DIRS.contains(&name.as_str()) || depth >= MAX_WALK_DEPTH {
                    continue;
                }
                stack.push((full, rel, depth + 1));
            } else if lmeta.is_file() && in_markdown_tab(&rel) {
                let mtime = lmeta.modified().unwrap_or(UNIX_EPOCH);
                results.push(make_md_file(rel, mtime));
            }
        }
    }
    results
}

/// Liste les fichiers Markdown du projet (hors chemins cachés, voir `in_markdown_tab`), les plus
/// récemment modifiés en premier.
pub fn list_markdown_files(project_root: &Path, is_git_repo: bool) -> Vec<MdFile> {
    let mut results = if is_git_repo {
        list_markdown_git(project_root).unwrap_or_else(|| list_markdown_walk(project_root))
    } else {
        list_markdown_walk(project_root)
    };
    results.sort_by(|a, b| b.mtime_ns.cmp(&a.mtime_ns).then_with(|| a.rel_path.cmp(&b.rel_path)));
    if results.len() > MAX_MD_RESULTS {
        results.truncate(MAX_MD_RESULTS);
    }
    results
}

fn list_project_files_git(project_root: &Path) -> Option<Vec<String>> {
    let out = git::run_t(
        project_root,
        &["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        None,
        Duration::from_secs(15),
    )
    .ok()?;
    if out.code != 0 {
        return None;
    }
    let mut results = Vec::new();
    for part in out.stdout.split(|b| *b == 0) {
        if part.is_empty() {
            continue;
        }
        let rel = String::from_utf8_lossy(part).into_owned();
        let full = project_root.join(&rel);
        let Ok(lmeta) = fs::symlink_metadata(&full) else {
            continue;
        };
        if lmeta.file_type().is_symlink() {
            // Lien symbolique : ignoré s'il pointe vers un dossier ou est cassé.
            let Ok(target) = fs::metadata(&full) else { continue };
            if !target.is_file() {
                continue;
            }
        } else if !lmeta.is_file() {
            continue;
        }
        results.push(rel);
    }
    Some(results)
}

fn list_project_files_walk(project_root: &Path) -> Vec<String> {
    let mut results = Vec::new();
    let mut visited = 0usize;
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(project_root.to_path_buf(), String::new(), 0)];

    while let Some((dir_path, rel_dir, depth)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir_path) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            if visited > MAX_WALK_ENTRIES {
                return results;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let full = entry.path();
            let Ok(lmeta) = fs::symlink_metadata(&full) else {
                continue;
            };
            if lmeta.file_type().is_symlink() {
                continue;
            }
            let rel = if rel_dir.is_empty() { name.clone() } else { format!("{rel_dir}/{name}") };
            if lmeta.is_dir() {
                if SKIP_DIRS.contains(&name.as_str()) || depth >= MAX_WALK_DEPTH {
                    continue;
                }
                stack.push((full, rel, depth + 1));
            } else if lmeta.is_file() {
                results.push(rel);
            }
        }
    }
    results
}

/// Liste tous les fichiers du projet (chemins relatifs triés), via git si le dossier est un dépôt,
/// sinon par parcours borné.
pub fn list_project_files(project_root: &Path, is_git_repo: bool) -> Vec<String> {
    let mut results = if is_git_repo {
        list_project_files_git(project_root).unwrap_or_else(|| list_project_files_walk(project_root))
    } else {
        list_project_files_walk(project_root)
    };
    results.sort();
    results.dedup();
    results
}

/// Texte affichable : séquences ANSI retirées, `\r` retirés (fins de ligne CRLF), autres caractères de
/// contrôle retirés sauf la tabulation et le saut de ligne.
pub fn clean_preview_text(text: &str) -> String {
    crate::agents::strip_ansi(text).chars().filter(|c| matches!(c, '\n' | '\t') || !c.is_control()).collect()
}

/// Lit un fichier pour l'aperçu (vérifie la taille, détecte les binaires, décode l'UTF-8 avec remplacement).
pub fn read_preview(path: &Path) -> PreviewData {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            return PreviewData::Error {
                message: i18n::trf("Lecture impossible : {error}", &[("error", &e.to_string())]),
            };
        }
    };
    if !meta.is_file() {
        return PreviewData::Error {
            message: i18n::trf("Lecture impossible : {error}", &[("error", i18n::tr("ce n'est pas un fichier ordinaire"))]),
        };
    }
    let size = meta.len();
    if size > MAX_PREVIEW_BYTES {
        let formatted = format_size(size);
        return PreviewData::TooLarge {
            size,
            message: i18n::trf("Fichier trop gros pour l'aperçu ({size})", &[("size", &formatted)]),
        };
    }
    let mut file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            return PreviewData::Error {
                message: i18n::trf("Lecture impossible : {error}", &[("error", &e.to_string())]),
            };
        }
    };
    let mut buf = Vec::with_capacity(size.min(MAX_PREVIEW_BYTES) as usize);
    let mut limited = file.by_ref().take(MAX_PREVIEW_BYTES + 1);
    if let Err(e) = limited.read_to_end(&mut buf) {
        return PreviewData::Error {
            message: i18n::trf("Lecture impossible : {error}", &[("error", &e.to_string())]),
        };
    }
    if buf.len() as u64 > MAX_PREVIEW_BYTES {
        let actual = buf.len() as u64;
        let formatted = format_size(actual);
        return PreviewData::TooLarge {
            size: actual,
            message: i18n::trf("Fichier trop gros pour l'aperçu ({size})", &[("size", &formatted)]),
        };
    }
    let probe_len = buf.len().min(BINARY_PROBE_BYTES);
    if buf[..probe_len].contains(&0) {
        return PreviewData::Binary {
            message: i18n::tr("Fichier binaire : pas d'aperçu").into(),
        };
    }
    let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
    let (_, mtime_ns) = system_time_to_ns(mtime);
    let is_markdown = path.to_str().is_some_and(is_markdown_path);
    let text = clean_preview_text(&String::from_utf8_lossy(&buf));
    PreviewData::Text { text, is_markdown, stamp: FileStamp { mtime_ns, size: buf.len() as u64 } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("sidetty-files-test-{}-{}-{n}", std::process::id(), tag));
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

    #[test]
    fn list_dir_sorting_hidden_symlinks_and_limit() {
        let tmp = TempDir::new("listdir");
        let root = tmp.path();
        fs::create_dir(root.join(".git")).unwrap();
        fs::create_dir(root.join(".github")).unwrap();
        fs::create_dir(root.join("Beta")).unwrap();
        fs::create_dir(root.join("alpha")).unwrap();
        fs::write(root.join(".gitignore"), "").unwrap();
        fs::write(root.join("Zebra.txt"), "z").unwrap();
        fs::write(root.join("apple.md"), "a").unwrap();
        symlink(root.join("alpha"), root.join("link_dir")).unwrap();
        symlink(root.join("apple.md"), root.join("link_file")).unwrap();

        let listing = list_dir(root, "");
        assert!(!listing.unreadable);
        assert_eq!(listing.truncated, 0);
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert!(!names.contains(&".git"));
        // Dossiers d'abord (triés sans casse), puis fichiers (triés sans casse).
        assert_eq!(names, vec![".github", "alpha", "Beta", "link_dir", ".gitignore", "apple.md", "link_file", "Zebra.txt"]);

        let link_dir = listing.entries.iter().find(|e| e.name == "link_dir").unwrap();
        assert!(link_dir.is_dir && link_dir.is_symlink && !link_dir.can_expand());
        let alpha = listing.entries.iter().find(|e| e.name == "alpha").unwrap();
        assert!(alpha.is_dir && !alpha.is_symlink && alpha.can_expand());
        let link_file = listing.entries.iter().find(|e| e.name == "link_file").unwrap();
        assert!(!link_file.is_dir && link_file.is_symlink);

        // Limite de 2 000 entrées.
        let big = root.join("big");
        fs::create_dir(&big).unwrap();
        for i in 0..(MAX_DIR_ENTRIES + 5) {
            fs::write(big.join(format!("f{i:04}.txt")), "").unwrap();
        }
        let big_listing = list_dir(root, "big");
        assert_eq!(big_listing.entries.len(), MAX_DIR_ENTRIES);
        assert_eq!(big_listing.truncated, 5);
    }

    #[test]
    fn git_ignored_root_and_subfolder() {
        let tmp = TempDir::new("ignored");
        let root = tmp.path();
        run_git_ok(root, &["init", "-q"]);
        fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::write(root.join("target/debug/bin"), "x").unwrap();
        fs::write(root.join("app.log"), "x").unwrap();
        fs::write(root.join("tracked.txt"), "ok").unwrap();
        fs::create_dir_all(root.join("sub/target/nested")).unwrap();
        fs::write(root.join("sub/target/nested/a"), "x").unwrap();
        fs::write(root.join("sub/debug.log"), "x").unwrap();
        fs::write(root.join("sub/keep.rs"), "fn main() {}").unwrap();
        run_git_ok(root, &["add", ".gitignore", "tracked.txt", "sub/keep.rs"]);

        // Projet à la racine.
        let root_ign = git_ignored(root);
        assert!(is_ignored("target", &root_ign));
        assert!(is_ignored("target/debug/bin", &root_ign));
        assert!(is_ignored("app.log", &root_ign));
        assert!(is_ignored("sub/debug.log", &root_ign));
        assert!(is_ignored("sub/target/nested/a", &root_ign));
        assert!(!is_ignored("tracked.txt", &root_ign));
        assert!(!is_ignored("sub/keep.rs", &root_ign));

        // Projet sous-dossier.
        let sub = root.join("sub");
        let sub_ign = git_ignored(&sub);
        assert!(is_ignored("target", &sub_ign));
        assert!(is_ignored("target/nested/a", &sub_ign));
        assert!(is_ignored("debug.log", &sub_ign));
        assert!(!is_ignored("keep.rs", &sub_ign));

        // Correspondance des statuts git pour un sous-dossier.
        let repo = git::Repo::discover(&sub).unwrap();
        let st = repo.status().unwrap();
        let (fmap, ddirs) = git_status_maps(&sub, &repo.root, &st);
        assert_eq!(fmap.get("keep.rs").map(|(c, _)| *c), Some('A'));
        assert!(!fmap.contains_key("tracked.txt"));
        assert!(ddirs.is_empty());

        fs::create_dir_all(sub.join("pkg")).unwrap();
        fs::write(sub.join("pkg/new.rs"), "x").unwrap();
        let st2 = repo.status().unwrap();
        let (fmap2, ddirs2) = git_status_maps(&sub, &repo.root, &st2);
        assert_eq!(fmap2.get("pkg/new.rs").map(|(c, _)| *c), Some('U'));
        assert!(ddirs2.contains("pkg"));
    }

    #[test]
    fn shared_fixtures_md_groups() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/md_groups/cases.toml");
        let table: toml::Table = fs::read_to_string(path).unwrap().parse().unwrap();
        for case in table["case"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let files: Vec<MdFile> = case["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| make_md_file(f.as_str().unwrap().to_string(), UNIX_EPOCH))
                .collect();
            let expanded: HashSet<String> = case["expanded"].as_array().unwrap().iter().map(|d| d.as_str().unwrap().to_string()).collect();
            let got: Vec<String> = md_rows(&files, &expanded)
                .iter()
                .map(|r| match r {
                    MdRow::Dir { dir, files, expanded } => format!("dir|{dir}|{}|{expanded}", files.len()),
                    MdRow::File(i) => format!("file|{}", files[*i].rel_path),
                })
                .collect();
            let expected: Vec<String> = case["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    let r = r.as_array().unwrap();
                    match r[0].as_str().unwrap() {
                        "dir" => format!("dir|{}|{}|{}", r[1].as_str().unwrap(), r[2].as_integer().unwrap(), r[3].as_bool().unwrap()),
                        _ => format!("file|{}", r[1].as_str().unwrap()),
                    }
                })
                .collect();
            assert_eq!(got, expected, "cas {name}");
        }
    }

    #[test]
    fn shared_fixtures_markdown_tab_paths() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/md_groups/cases.toml");
        let table: toml::Table = fs::read_to_string(path).unwrap().parse().unwrap();
        let listed = table["listed"].as_table().unwrap();
        for (key, expected) in [("yes", true), ("no", false)] {
            for rel in listed[key].as_array().unwrap() {
                let rel = rel.as_str().unwrap();
                assert_eq!(in_markdown_tab(rel), expected, "{rel}");
            }
        }
    }

    #[test]
    fn list_markdown_in_git_repo_and_outside() {
        let tmp = TempDir::new("markdown");
        let root = tmp.path();
        run_git_ok(root, &["init", "-q"]);
        fs::write(root.join(".gitignore"), "ignored.md\n").unwrap();
        fs::write(root.join("old.md"), "# old").unwrap();
        fs::write(root.join("NEW.MD"), "# new").unwrap();
        fs::write(root.join("deleted.md"), "# del").unwrap();
        fs::write(root.join("ignored.md"), "# ign").unwrap();
        fs::write(root.join("notes.txt"), "txt").unwrap();
        // Dossiers cachés (skills d'outils d'IA, .github) : absents de l'onglet, suivis ou non.
        fs::create_dir_all(root.join(".agents/skills/review")).unwrap();
        fs::write(root.join(".agents/skills/review/SKILL.md"), "# skill").unwrap();
        fs::create_dir_all(root.join(".github")).unwrap();
        fs::write(root.join(".github/release-notes.md"), "# notes").unwrap();
        run_git_ok(root, &["add", ".gitignore", "old.md", "deleted.md", ".github/release-notes.md"]);
        run_git_ok(root, &["commit", "-q", "-m", "init"]);
        fs::remove_file(root.join("deleted.md")).unwrap();

        // Dates de modification forcées.
        let t_old = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let t_new = UNIX_EPOCH + Duration::from_secs(1_700_000_500);
        fs::File::options().write(true).open(root.join("old.md")).unwrap().set_modified(t_old).unwrap();
        fs::File::options().write(true).open(root.join("NEW.MD")).unwrap().set_modified(t_new).unwrap();

        let md_git = list_markdown_files(root, true);
        let rels: Vec<&str> = md_git.iter().map(|m| m.rel_path.as_str()).collect();
        assert_eq!(rels, vec!["NEW.MD", "old.md"]);

        // Hors dépôt : dossiers sautés.
        let non_git = TempDir::new("markdown-nogit");
        let ng = non_git.path();
        fs::create_dir_all(ng.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(ng.join("target")).unwrap();
        fs::create_dir_all(ng.join("docs")).unwrap();
        fs::write(ng.join("node_modules/pkg/readme.md"), "skip").unwrap();
        fs::write(ng.join("target/out.md"), "skip").unwrap();
        fs::write(ng.join("docs/guide.markdown"), "ok").unwrap();
        fs::create_dir_all(ng.join(".claude/agents")).unwrap();
        fs::write(ng.join(".claude/agents/reviewer.md"), "skip").unwrap();
        fs::write(ng.join("docs/.draft.md"), "skip").unwrap();
        let md_nogit = list_markdown_files(ng, false);
        let ng_rels: Vec<&str> = md_nogit.iter().map(|m| m.rel_path.as_str()).collect();
        assert_eq!(ng_rels, vec!["docs/guide.markdown"]);
    }

    #[test]
    fn read_preview_edge_cases() {
        let tmp = TempDir::new("preview");
        let root = tmp.path();

        // Introuvable.
        assert!(matches!(read_preview(&root.join("absent.md")), PreviewData::Error { .. }));

        // Binaire.
        let bin_path = root.join("bin.dat");
        fs::write(&bin_path, b"abc\0def").unwrap();
        assert!(matches!(read_preview(&bin_path), PreviewData::Binary { .. }));

        // UTF-8 invalide.
        let bad_utf8 = root.join("bad.txt");
        fs::write(&bad_utf8, b"bonjour \xff\xfe fin").unwrap();
        match read_preview(&bad_utf8) {
            PreviewData::Text { text, is_markdown, .. } => {
                assert!(!is_markdown);
                assert!(text.contains('\u{FFFD}'));
                assert!(text.starts_with("bonjour "));
            }
            other => panic!("attendu Text, obtenu {other:?}"),
        }

        // Séquences ANSI, CRLF et caractères de contrôle.
        let ctrl = root.join("ctrl.log");
        fs::write(&ctrl, "\x1b[31mrouge\x1b[0m\r\nbip\x07\u{94} fin\ttab").unwrap();
        match read_preview(&ctrl) {
            PreviewData::Text { text, .. } => assert_eq!(text, "rouge\nbip fin\ttab"),
            other => panic!("attendu Text, obtenu {other:?}"),
        }

        // Trop gros (> 2 Mio).
        let huge = root.join("huge.md");
        fs::write(&huge, vec![b'a'; (MAX_PREVIEW_BYTES as usize) + 10]).unwrap();
        assert!(matches!(read_preview(&huge), PreviewData::TooLarge { .. }));

        // Tube nommé (FIFO) : refusé immédiatement sans bloquer.
        let fifo = root.join("pipe.md");
        let c_fifo = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
        assert!(matches!(read_preview(&fifo), PreviewData::Error { .. }));
    }

    #[test]
    fn list_markdown_deduplicates_merge_conflicts() {
        let tmp = TempDir::new("md-conflict");
        let root = tmp.path();
        run_git_ok(root, &["init", "-q"]);
        fs::write(root.join("README.md"), "base\n").unwrap();
        run_git_ok(root, &["add", "README.md"]);
        run_git_ok(root, &["commit", "-q", "-m", "base"]);
        run_git_ok(root, &["checkout", "-q", "-b", "other"]);
        fs::write(root.join("README.md"), "other\n").unwrap();
        run_git_ok(root, &["commit", "-q", "-am", "other"]);
        run_git_ok(root, &["checkout", "-q", "-"]);
        fs::write(root.join("README.md"), "main\n").unwrap();
        run_git_ok(root, &["commit", "-q", "-am", "main"]);
        let _ = Command::new("git").args(["merge", "other"]).current_dir(root).output();
        let mds = list_markdown_files(root, true);
        let rels: Vec<&str> = mds.iter().map(|m| m.rel_path.as_str()).collect();
        assert_eq!(rels, vec!["README.md"]);
    }

    #[test]
    fn list_project_files_in_git_repo_and_outside() {
        let tmp = TempDir::new("project-files");
        let root = tmp.path();
        run_git_ok(root, &["init", "-q"]);
        fs::write(root.join(".gitignore"), "*.log\nignored_dir/\n").unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("ignored_dir")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(root.join("deleted.txt"), "gone\n").unwrap();
        fs::write(root.join("untracked.md"), "# new\n").unwrap();
        fs::write(root.join("debug.log"), "ign\n").unwrap();
        fs::write(root.join("ignored_dir/secret.txt"), "ign\n").unwrap();
        symlink(root.join("src/main.rs"), root.join("link_file.rs")).unwrap();
        symlink(root.join("src"), root.join("link_dir")).unwrap();
        symlink(root.join("missing_target.txt"), root.join("broken_link.txt")).unwrap();
        run_git_ok(root, &["add", ".gitignore", "src/main.rs", "deleted.txt", "link_file.rs", "link_dir", "broken_link.txt"]);
        run_git_ok(root, &["commit", "-q", "-m", "init"]);
        fs::remove_file(root.join("deleted.txt")).unwrap();

        let files_git = list_project_files(root, true);
        assert_eq!(files_git, vec![".gitignore", "link_file.rs", "src/main.rs", "untracked.md"]);

        // Hors dépôt git : dossiers sautés et liens symboliques ignorés.
        let non_git = TempDir::new("project-files-nogit");
        let ng = non_git.path();
        fs::create_dir_all(ng.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(ng.join("target")).unwrap();
        fs::create_dir_all(ng.join("src")).unwrap();
        fs::write(ng.join("node_modules/pkg/index.js"), "skip").unwrap();
        fs::write(ng.join("target/out.bin"), "skip").unwrap();
        fs::write(ng.join("src/app.py"), "ok").unwrap();
        fs::write(ng.join("README.md"), "# doc").unwrap();
        symlink(ng.join("README.md"), ng.join("link.md")).unwrap();

        let files_nogit = list_project_files(ng, false);
        assert_eq!(files_nogit, vec!["README.md", "src/app.py"]);
    }
}
