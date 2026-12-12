//! Ouverture d'un fichier dans l'éditeur de l'utilisateur (nano par défaut, sinon Helix).
//!
//! sidetty ne lance pas l'éditeur lui-même : il tape la commande dans un shell neuf du projet,
//! qui garde ainsi l'environnement de l'utilisateur. Ce module ne fait que des calculs purs
//! (choix de l'éditeur, arguments, citation, réutilisation) ; même logique dans
//! `gtk/sidetty/files/editor.py`, vérifiée par `tests/fixtures/editor/cases.toml`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static DL_SEQ: AtomicU64 = AtomicU64::new(0);
static HELIX_INSTALL_LOCK: Mutex<()> = Mutex::new(());

use crate::i18n;

/// Une cible à ouvrir : chemin absolu, ligne et colonne facultatives (à partir de 1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub file: String,
    pub line: Option<usize>,
    pub col: Option<usize>,
}

/// Nom de base du programme (`/usr/bin/hx` → `hx`).
fn program_name(editor: &[String]) -> &str {
    editor.first().map(|p| p.rsplit('/').next().unwrap_or(p)).unwrap_or("")
}

fn is_helix(name: &str) -> bool {
    matches!(name, "hx" | "helix")
}

fn is_template(editor: &[String]) -> bool {
    editor.iter().any(|a| a.contains("{file}"))
}

fn explicit_editor(config: Option<&[String]>, visual: Option<&str>, env_editor: Option<&str>) -> Option<Vec<String>> {
    if let Some(argv) = config.filter(|a| !a.is_empty()) {
        return Some(argv.to_vec());
    }
    for var in [visual, env_editor].into_iter().flatten() {
        if let Ok(argv) = crate::config::split_command(var) {
            if !argv.is_empty() {
                return Some(argv);
            }
        }
    }
    None
}

/// Éditeur à utiliser : réglage `editor`, puis `$VISUAL`, puis `$EDITOR`, puis `nano` ou Helix
/// dans le `PATH` (`nano`, puis `hx`, ou `helix` sous Arch).
pub fn resolve(config: Option<&[String]>, visual: Option<&str>, env_editor: Option<&str>, in_path: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
    if let Some(argv) = explicit_editor(config, visual, env_editor) {
        return Some(argv);
    }
    ["nano", "hx", "helix"].into_iter().find(|name| in_path(name)).map(|name| vec![name.to_string()])
}

/// Résout l'éditeur en tenant compte du Helix téléchargé par sidetty : un réglage explicite
/// (`editor`, `$VISUAL`, `$EDITOR`) reste prioritaire ; sans réglage, un Helix déjà installé par
/// sidetty passe avant `nano` (un Helix du `PATH` restant prioritaire).
pub fn resolve_with_managed(
    config: Option<&[String]>,
    visual: Option<&str>,
    env_editor: Option<&str>,
    managed: Option<&str>,
    in_path: &dyn Fn(&str) -> bool,
) -> Option<Vec<String>> {
    if let Some(explicit) = explicit_editor(config, visual, env_editor) {
        return with_managed_helix(Some(explicit), managed, in_path);
    }
    if let Some(managed) = managed {
        if let Some(sys_hx) = ["hx", "helix"].into_iter().find(|name| in_path(name)) {
            return Some(vec![sys_hx.to_string()]);
        }
        return Some(vec![managed.to_string()]);
    }
    resolve(None, None, None, in_path)
}

/// Vrai si `program` est exécutable : chemin donné tel quel, sinon cherché dans le `PATH`.
pub fn in_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let is_exec = |p: &Path| p.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false);
    if program.contains('/') {
        return is_exec(Path::new(program));
    }
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| is_exec(&dir.join(program))))
        .unwrap_or(false)
}

/// Éditeur résolu avec l'environnement réel du processus, Helix téléchargé par sidetty compris.
pub fn resolve_from_env(config: Option<&[String]>) -> Option<Vec<String>> {
    let visual = std::env::var("VISUAL").ok();
    let env_editor = std::env::var("EDITOR").ok();
    let managed = managed_hx_from_env().map(|p| p.to_string_lossy().into_owned());
    resolve_with_managed(config, visual.as_deref(), env_editor.as_deref(), managed.as_deref(), &in_path)
}

// ------------------------------------------------------------------ //
// Helix téléchargé par sidetty
// ------------------------------------------------------------------ //

/// Version de Helix que sidetty télécharge (archive officielle, empreinte vérifiée).
pub const HELIX_VERSION: &str = "25.07.1";

/// Taille approximative du téléchargement, pour prévenir l'utilisateur.
pub const HELIX_DOWNLOAD_MB: u32 = 17;

/// Archive officielle de Helix pour l'architecture (`std::env::consts::ARCH`) : nom, empreinte
/// SHA-256 et taille en octets (pour la barre de progression). `None` pour une machine sans
/// version officielle.
pub fn helix_asset(arch: &str) -> Option<(String, &'static str, u64)> {
    let (arch, sha256, size) = match arch {
        "x86_64" | "amd64" => ("x86_64", "3f08e63ecd388fff657ad39722f88bb03dcf326f1f2da2700d99e1dc40ab2e8b", 16_636_076),
        "aarch64" | "arm64" => ("aarch64", "ce23fa8d395e633e3e54c052012f11965d91d8d5c2bfa659685f50430b4f8175", 15_607_936),
        _ => return None,
    };
    Some((format!("helix-{HELIX_VERSION}-{arch}-linux.tar.xz"), sha256, size))
}

/// Adresse de téléchargement d'une archive de Helix.
pub fn helix_url(asset: &str) -> String {
    format!("https://github.com/helix-editor/helix/releases/download/{HELIX_VERSION}/{asset}")
}

/// Dossier de Helix installé par sidetty : `$XDG_DATA_HOME/sidetty/helix/<version>`, sinon
/// `~/.local/share/sidetty/helix/<version>`. Helix y trouve son dossier `runtime` à côté de `hx`.
pub fn managed_helix_dir(data_home: Option<&str>, home: &str) -> PathBuf {
    let base = match data_home.filter(|d| d.starts_with('/')) {
        Some(d) => PathBuf::from(d),
        None => Path::new(home).join(".local/share"),
    };
    base.join("sidetty").join("helix").join(HELIX_VERSION)
}

/// `hx` installé par sidetty, s'il est là.
pub fn managed_hx_from_env() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    let data_home = std::env::var("XDG_DATA_HOME").ok();
    let hx = managed_helix_dir(data_home.as_deref(), &home).join("hx");
    in_path(&hx.to_string_lossy()).then_some(hx)
}

/// Branche le Helix de sidetty (`managed`) : il remplace un `hx`/`helix` introuvable dans le
/// PATH, et sert d'éditeur quand aucun autre n'est trouvé.
pub fn with_managed_helix(resolved: Option<Vec<String>>, managed: Option<&str>, in_path: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
    let Some(managed) = managed else { return resolved };
    match resolved {
        None => Some(vec![managed.to_string()]),
        Some(mut argv) => {
            if matches!(argv.first().map(String::as_str), Some("hx" | "helix")) && !in_path(&argv[0]) {
                argv[0] = managed.to_string();
            }
            Some(argv)
        }
    }
}

/// Vrai si Helix est utilisable : dans le PATH, ou téléchargé par sidetty.
pub fn helix_available() -> bool {
    in_path("hx") || in_path("helix") || managed_hx_from_env().is_some()
}

/// Étape du téléchargement de Helix, pour la fenêtre de progression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelixProgress {
    /// Octets reçus sur le total attendu.
    Download { done: u64, total: u64 },
    /// Vérification de l'empreinte de l'archive.
    Verify,
    /// Extraction et mise en place.
    Install,
}

/// Lance un programme de téléchargement et attend sa fin en signalant les octets déjà écrits
/// dans `archive`. Arrête le programme si `cancel` passe à vrai : `Err` (annulé).
fn fetch_watched(cmd: &mut Command, archive: &Path, total: u64, progress: &dyn Fn(HelixProgress), cancel: &AtomicBool) -> Result<bool, ()> {
    use std::process::Stdio;
    let Ok(mut child) = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
        return Ok(false);
    };
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(());
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) => {}
            Err(_) => return Ok(false),
        }
        let done = std::fs::metadata(archive).map(|m| m.len()).unwrap_or(0);
        progress(HelixProgress::Download { done: done.min(total), total });
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Télécharge l'archive officielle de Helix (curl, sinon wget), vérifie son empreinte, puis
/// l'installe dans `managed_helix_dir`. `progress` reçoit chaque étape ; `cancel` à vrai arrête
/// le téléchargement. Appel bloquant : à lancer hors du fil de l'interface.
pub fn download_helix(arch: &str, progress: &dyn Fn(HelixProgress), cancel: &AtomicBool) -> Result<PathBuf, String> {
    let (asset, sha256, total) =
        helix_asset(arch).ok_or_else(|| i18n::trf("Pas de version officielle de Helix pour cette machine ({arch})", &[("arch", arch)]))?;
    if !in_path("curl") && !in_path("wget") {
        return Err(i18n::tr("Pour télécharger Helix, installe curl ou wget.").to_string());
    }
    let data_home = std::env::var("XDG_DATA_HOME").ok();
    let home = std::env::var("HOME").ok();
    if !data_home.as_deref().is_some_and(|d| d.starts_with('/')) && home.as_deref().unwrap_or("").is_empty() {
        return Err("HOME".to_string());
    }
    let final_dir = managed_helix_dir(data_home.as_deref(), home.as_deref().unwrap_or(""));
    let root = final_dir.parent().map(Path::to_path_buf).unwrap_or_else(|| final_dir.clone());
    let seq = DL_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = root.join(format!(".download-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let cancelled = || i18n::tr("Téléchargement de Helix annulé.").to_string();
    let result = (|| {
        let archive = tmp.join(&asset);
        let url = helix_url(&asset);
        progress(HelixProgress::Download { done: 0, total });
        let mut fetched = false;
        if in_path("curl") {
            let mut curl = Command::new("curl");
            curl.args(["-fsSL", "--retry", "2", "--connect-timeout", "15", "--max-time", "600", "-o"]).arg(&archive).arg(&url);
            fetched = fetch_watched(&mut curl, &archive, total, progress, cancel).map_err(|_| cancelled())?;
        }
        if !fetched && in_path("wget") {
            let mut wget = Command::new("wget");
            wget.args(["-q", "-T", "30", "-O"]).arg(&archive).arg(&url);
            fetched = fetch_watched(&mut wget, &archive, total, progress, cancel).map_err(|_| cancelled())?;
        }
        if !fetched {
            return Err(i18n::tr("Téléchargement de Helix impossible : vérifie ta connexion.").to_string());
        }
        progress(HelixProgress::Verify);
        let sum = Command::new("sha256sum").arg(&archive).output().map_err(|e| format!("sha256sum: {e}"))?;
        let sum = String::from_utf8_lossy(&sum.stdout);
        if sum.split_whitespace().next() != Some(sha256) {
            return Err(i18n::tr("Helix téléchargé ne correspond pas à l'archive officielle : fichier rejeté.").to_string());
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        progress(HelixProgress::Install);
        let extracted = Command::new("tar").arg("-xJf").arg(&archive).arg("-C").arg(&tmp).status().is_ok_and(|s| s.success());
        let top = tmp.join(asset.trim_end_matches(".tar.xz"));
        if !extracted || !top.join("hx").is_file() {
            return Err(i18n::tr("Archive de Helix illisible : extraction impossible.").to_string());
        }
        let _guard = HELIX_INSTALL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let _ = std::fs::remove_dir_all(&final_dir);
        std::fs::rename(&top, &final_dir).map_err(|e| format!("{}: {e}", final_dir.display()))?;
        Ok(final_dir.join("hx"))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

// ------------------------------------------------------------------ //
// Thème de Helix qui suit celui de sidetty
// ------------------------------------------------------------------ //

/// Thème « sidetty » pour Helix (fichier partagé avec la version de bureau).
pub const HELIX_THEME: &str = include_str!("../../assets/helix.toml");

/// Réglages passés au Helix de sidetty (`hx -c`) quand l'utilisateur n'a pas les siens.
pub const HELIX_CONFIG: &str = "# Helix settings used when sidetty starts the Helix it downloaded and you have no\n\
# ~/.config/helix/config.toml. sidetty rewrites this file: put your own settings there instead.\n\
theme = \"sidetty\"\n\
\n\
[editor]\n\
popup-border = \"all\"\n";

/// Ajoute `-c <réglages de sidetty>` à la commande quand elle lance le Helix de sidetty
/// (`managed`, chemin de son `hx`) et que l'utilisateur n'a pas de configuration Helix à lui :
/// Helix prend alors le thème « sidetty ». Sinon, la commande reste telle quelle.
pub fn with_helix_theme(argv: Vec<String>, managed: Option<&str>, user_config: bool) -> Vec<String> {
    let Some(managed) = managed else { return argv };
    if user_config || argv.first().map(String::as_str) != Some(managed) {
        return argv;
    }
    if argv.iter().skip(1).any(|a| a == "-c" || a == "--config" || a.starts_with("--config=")) {
        return argv;
    }
    let Some(root) = Path::new(managed).parent().and_then(Path::parent) else { return argv };
    let mut out = vec![argv[0].clone(), "-c".to_string(), root.join("config.toml").to_string_lossy().into_owned()];
    out.extend(argv.into_iter().skip(1));
    out
}

/// Fichier de configuration de Helix de l'utilisateur (`$XDG_CONFIG_HOME/helix/config.toml`).
fn user_helix_config(config_home: Option<&str>, home: &str) -> PathBuf {
    let base = match config_home.filter(|d| d.starts_with('/')) {
        Some(d) => PathBuf::from(d),
        None => Path::new(home).join(".config"),
    };
    base.join("helix").join("config.toml")
}

/// Écrit `content` dans `path` s'il n'y est pas déjà.
fn write_if_changed(path: &Path, content: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|c| c == content) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, content)
}

/// `with_helix_theme` avec l'environnement réel, en (ré)écrivant le thème et les réglages de
/// sidetty à côté de son Helix. En cas d'échec d'écriture, Helix garde ses couleurs par défaut.
pub fn apply_helix_theme(argv: Vec<String>) -> Vec<String> {
    let Some(managed) = managed_hx_from_env() else { return argv };
    let home = std::env::var("HOME").unwrap_or_default();
    let user_config = user_helix_config(std::env::var("XDG_CONFIG_HOME").ok().as_deref(), &home).is_file();
    let managed = managed.to_string_lossy().into_owned();
    let themed = with_helix_theme(argv.clone(), Some(&managed), user_config);
    if themed.len() == argv.len() {
        return argv;
    }
    let theme = Path::new(&managed).with_file_name("runtime").join("themes").join("sidetty.toml");
    if write_if_changed(&theme, HELIX_THEME).is_err() || write_if_changed(Path::new(&themed[2]), HELIX_CONFIG).is_err() {
        return argv;
    }
    themed
}

// ------------------------------------------------------------------ //
// Réglages confort pour nano et rappel de commandes des éditeurs
// ------------------------------------------------------------------ //

/// Fichiers de configuration de nano de l'utilisateur (`~/.nanorc` et `$XDG_CONFIG_HOME/nano/nanorc`).
pub fn user_nano_configs(config_home: Option<&str>, home: &str) -> [PathBuf; 2] {
    let base = match config_home.filter(|d| d.starts_with('/')) {
        Some(d) => PathBuf::from(d),
        None => Path::new(home).join(".config"),
    };
    [Path::new(home).join(".nanorc"), base.join("nano").join("nanorc")]
}

/// Ajoute `-l -m -i` (numéros de ligne, souris, indentation auto) quand la commande lance
/// `nano` sans options et que l'utilisateur n'a pas de configuration nano à lui. Sans `-f`,
/// `/etc/nanorc` reste lu : la coloration syntaxique du système reste active.
pub fn with_nano_defaults(argv: Vec<String>, user_config: bool) -> Vec<String> {
    if user_config || argv.len() != 1 || program_name(&argv) != "nano" {
        return argv;
    }
    vec![argv[0].clone(), "-l".to_string(), "-m".to_string(), "-i".to_string()]
}

/// `with_nano_defaults` avec l'environnement réel.
pub fn apply_nano_defaults(argv: Vec<String>) -> Vec<String> {
    if argv.len() != 1 || program_name(&argv) != "nano" {
        return argv;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let config_home = std::env::var("XDG_CONFIG_HOME").ok();
    let user_config = if home.is_empty() {
        config_home
            .as_deref()
            .filter(|d| d.starts_with('/'))
            .is_some_and(|d| Path::new(d).join("nano").join("nanorc").is_file())
    } else {
        user_nano_configs(config_home.as_deref(), &home).iter().any(|p| p.is_file())
    };
    with_nano_defaults(argv, user_config)
}

/// Vrai si `argv` lance `nano` avec l'option `-F` / `--multibuffer`.
pub fn has_nano_multibuffer(argv: &[String]) -> bool {
    if program_name(argv) != "nano" {
        return false;
    }
    for arg in argv.iter().skip(1) {
        if arg == "--" {
            break;
        }
        if arg == "--multibuffer" {
            return true;
        }
        if let Some(rest) = arg.strip_prefix('-') {
            if !rest.starts_with('-') {
                let first = rest.chars().next();
                if first.is_some_and(|c| !"CJQTXYfors".contains(c)) && rest.contains('F') {
                    return true;
                }
            }
        }
    }
    false
}

/// Ajoute `-F` (`--multibuffer`) à `nano` quand `editor_reuse` est actif, afin que `Ctrl+R`
/// ouvre chaque fichier dans un nouvel espace sans jamais l'insérer dans le fichier en cours.
pub fn with_nano_multibuffer(argv: Vec<String>, reuse: bool) -> Vec<String> {
    if !reuse || program_name(&argv) != "nano" || has_nano_multibuffer(&argv) {
        return argv;
    }
    let mut out = Vec::with_capacity(argv.len() + 1);
    out.push(argv[0].clone());
    out.push("-F".to_string());
    out.extend(argv.into_iter().skip(1));
    out
}

/// Court rappel des commandes essentielles de l'éditeur, traduit (`None` si inconnu).
pub fn command_hint(program: &str) -> Option<&'static str> {
    let raw = program.trim();
    if raw.is_empty() {
        return None;
    }
    let parsed = crate::config::split_command(raw).ok();
    let first = parsed
        .as_deref()
        .and_then(|v| v.first().map(String::as_str))
        .or_else(|| raw.split_whitespace().next())
        .unwrap_or("");
    let name = first.rsplit('/').next().unwrap_or(first);
    match name {
        "nano" => Some(i18n::tr("nano : Ctrl+S enregistrer · Ctrl+X quitter · Ctrl+W chercher · Alt+u annuler · Ctrl+G aide")),
        "hx" | "helix" => Some(i18n::tr("Helix : i écrire · Échap normal · :wq enregistrer et quitter · :q! quitter · Espace menu")),
        "nvim" | "vim" | "vi" => Some(i18n::tr("Vim : i écrire · Échap normal · :wq enregistrer et quitter · :q! quitter · / chercher")),
        "micro" => Some(i18n::tr("micro : Ctrl+S enregistrer · Ctrl+Q quitter · Ctrl+F chercher · Ctrl+Z annuler")),
        "emacs" => Some(i18n::tr("Emacs : Ctrl+X Ctrl+S enregistrer · Ctrl+X Ctrl+C quitter · Ctrl+S chercher")),
        "kak" => Some(i18n::tr("Kakoune : i écrire · Échap normal · :wq enregistrer et quitter · :q! quitter")),
        _ => None,
    }
}

/// Commande complète qui ouvre `target` dans `editor`.
pub fn build_argv(editor: &[String], target: &Target) -> Vec<String> {
    if is_template(editor) {
        let line = target.line.unwrap_or(1).to_string();
        let col = target.col.unwrap_or(1).to_string();
        return editor
            .iter()
            .map(|a| a.replace("{file}", &target.file).replace("{line}", &line).replace("{col}", &col))
            .collect();
    }
    let mut argv = editor.to_vec();
    let file = target.file.clone();
    let Some(line) = target.line else {
        argv.push(file);
        return argv;
    };
    let name = program_name(editor);
    if is_helix(name) {
        argv.push(match target.col {
            Some(col) => format!("{file}:{line}:{col}"),
            None => format!("{file}:{line}"),
        });
        return argv;
    }
    let jump = match (name, target.col) {
        ("kak" | "micro" | "emacs", Some(col)) => format!("+{line}:{col}"),
        ("nano", Some(col)) => format!("+{line},{col}"),
        _ => format!("+{line}"),
    };
    argv.push(jump);
    argv.push(file);
    argv
}

/// Cite un argument pour bash, zsh et fish : intact s'il ne contient que des caractères sûrs,
/// sinon entre guillemets simples (`'` → `'\''`).
pub fn quote(arg: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_+:,./-".contains(c);
    if !arg.is_empty() && arg.chars().all(safe) {
        return arg.to_string();
    }
    format!("'{}'", arg.replace('\'', "'\\''"))
}

/// Ligne tapée dans le shell (sans Entrée).
pub fn shell_line(argv: &[String]) -> String {
    argv.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ")
}

/// Noms de processus (`/proc/<pid>/comm`) qui comptent comme cet éditeur, pour le réutiliser.
pub fn process_names(editor: &[String]) -> &'static [&'static str] {
    match program_name(editor) {
        "hx" | "helix" => &["hx", "helix"],
        "nano" => &["nano"],
        "nvim" => &["nvim"],
        "vim" => &["vim"],
        "vi" => &["vi", "vim"],
        _ => &[],
    }
}

/// Vrai si la barre de titre de nano (`title`, première ligne de son écran) affiche `file`, le
/// chemin tel que sidetty l'a passé à nano : le tampon courant est alors ce fichier. nano y tronque
/// à gauche (`...`) un chemin trop long ; il faut alors en voir au moins le dernier dossier.
pub fn nano_title_shows(title: &str, file: &str) -> bool {
    if file.is_empty() {
        return false;
    }
    let row = title.trim_end();
    let bounded = |start: usize, end: usize| {
        (start == 0 || row[..start].ends_with(' ')) && (end == row.len() || row[end..].starts_with(' '))
    };
    if row.char_indices().any(|(i, _)| row[i..].starts_with(file) && bounded(i, i + file.len())) {
        return true;
    }
    let file_chars: Vec<char> = file.chars().collect();
    let base = file.rsplit('/').next().unwrap_or(file).chars().count();
    for mark in ["...", "…"] {
        if let Some(rest) = row.strip_prefix(mark) {
            let rest: Vec<char> = rest.chars().collect();
            for k in (base + 1..=rest.len().min(file_chars.len())).rev() {
                if (k == rest.len() || rest[k] == ' ') && file_chars.ends_with(&rest[..k]) {
                    return true;
                }
            }
        }
    }
    false
}

/// Séquences d'octets à envoyer à un `nano -F` déjà ouvert pour ouvrir `target` (ou aller à sa
/// ligne si c'est déjà le fichier courant). `None` si l'éditeur n'est pas `nano` ou si le chemin
/// contient un caractère de contrôle.
pub fn nano_reuse_steps(editor: &[String], target: &Target, same_file: bool) -> Option<Vec<Vec<u8>>> {
    if program_name(editor) != "nano" {
        return None;
    }
    let file = &target.file;
    if file.is_empty() || file.chars().any(|c| c.is_control()) {
        return None;
    }
    let goto = target.line.map(|l| match target.col {
        Some(c) => format!("\x1f{l},{c}\r").into_bytes(),
        None => format!("\x1f{l}\r").into_bytes(),
    });
    if same_file {
        return Some(match goto {
            Some(g) => vec![b"\x03".to_vec(), g],
            None => Vec::new(),
        });
    }
    let mut open = Vec::with_capacity(file.len() + 2);
    open.push(0x12);
    open.extend_from_slice(file.as_bytes());
    open.push(b'\r');
    let mut steps = vec![b"\x03".to_vec(), open];
    if let Some(g) = goto {
        steps.push(g);
    }
    Some(steps)
}

/// Commande à taper (après Échap, sans Entrée) dans un éditeur déjà ouvert pour y ouvrir
/// `target` ; None si l'éditeur ne s'y prête pas ou si le chemin contient un caractère que
/// la ligne de commande de l'éditeur interpréterait.
pub fn reuse_command(editor: &[String], target: &Target) -> Option<String> {
    let file = &target.file;
    if file.chars().any(|c| c.is_whitespace() || c.is_control() || "'\"\\%#|`*?[]${};".contains(c)) {
        return None;
    }
    let name = program_name(editor);
    if is_helix(name) {
        if file.contains(':') {
            return None;
        }
        return Some(match (target.line, target.col) {
            (Some(l), Some(c)) => format!(":open {file}:{l}:{c}"),
            (Some(l), None) => format!(":open {file}:{l}"),
            (None, _) => format!(":open {file}"),
        });
    }
    if matches!(name, "nvim" | "vim" | "vi") {
        return Some(match target.line {
            Some(l) => format!(":drop +{l} {file}"),
            None => format!(":drop {file}"),
        });
    }
    None
}

/// Lettres des raccourcis `Alt+Maj` que sidetty laisse au programme au premier plan, parce
/// qu'il s'en sert : dans Helix, `Alt-U` (later) et `Alt-C` (copy_selection_on_prev_line).
pub fn passthrough_keys(foreground: Option<&str>) -> &'static str {
    match foreground {
        Some(name) if is_helix(name) => "CU",
        _ => "",
    }
}

/// Première ligne (côté nouveau fichier) du premier bloc d'un diff unifié :
/// `@@ -a,b +c,d @@` → `c` (au moins 1).
pub fn first_hunk_line(diff: &str) -> Option<usize> {
    let hunk = diff.lines().find(|l| l.starts_with("@@ "))?;
    let plus = hunk.split_whitespace().find(|w| w.starts_with('+'))?;
    let start = plus[1..].split(',').next()?.parse::<usize>().ok()?;
    Some(start.max(1))
}

fn unquote_os_release_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_known_distro(id: &str) -> bool {
    matches!(id, "ubuntu" | "debian" | "fedora" | "arch")
}

/// Détecte la distribution Linux depuis le texte de `/etc/os-release` (`ID` puis `ID_LIKE`).
/// Renvoie une famille connue (`ubuntu`, `debian`, `fedora`, `arch`) si reconnue, sinon `ID`.
pub fn distro_from_os_release(text: &str) -> Option<String> {
    let mut id: Option<String> = None;
    let mut id_like: Option<String> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else { continue };
        let key = key.trim();
        let val = unquote_os_release_value(val).to_ascii_lowercase();
        match key {
            "ID" => id = Some(val),
            "ID_LIKE" => id_like = Some(val),
            _ => {}
        }
    }

    if let Some(ref d) = id {
        if is_known_distro(d) {
            return Some(d.clone());
        }
    }
    if let Some(ref likes) = id_like {
        for word in likes.split_whitespace() {
            if is_known_distro(word) {
                return Some(word.to_string());
            }
        }
    }
    id.filter(|s| !s.is_empty())
}

/// Lit `/etc/os-release` et renvoie la distribution détectée (`None` si illisible).
pub fn distro_from_system() -> Option<String> {
    let text = std::fs::read_to_string("/etc/os-release").ok()?;
    distro_from_os_release(&text)
}

/// Commande d'installation de Helix adaptée à la distribution (`None` si inconnue).
pub fn helix_install_hint(distro: Option<&str>) -> Option<&'static str> {
    match distro.map(|d| d.trim().to_ascii_lowercase()).as_deref() {
        Some("ubuntu" | "debian") => Some("sudo apt install hx"),
        Some("fedora") => Some("sudo dnf install helix"),
        Some("arch") => Some("sudo pacman -S helix"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn strings(v: &toml::Value) -> Vec<String> {
        v.as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect()
    }

    fn target(t: &toml::Table) -> Target {
        Target {
            file: t["file"].as_str().unwrap().to_string(),
            line: t.get("line").and_then(|v| v.as_integer()).map(|n| n as usize),
            col: t.get("col").and_then(|v| v.as_integer()).map(|n| n as usize),
        }
    }

    fn fixtures() -> toml::Table {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/editor/cases.toml");
        let raw = fs::read_to_string(path).expect("tests/fixtures/editor/cases.toml manquant");
        raw.parse().expect("cases.toml invalide")
    }

    fn cases(section: &str) -> Vec<toml::Table> {
        fixtures()[section].as_array().unwrap().iter().map(|c| c.as_table().unwrap().clone()).collect()
    }

    #[test]
    fn shared_fixtures_resolve() {
        for case in cases("resolve") {
            let name = case["name"].as_str().unwrap();
            let config = case.get("config").map(strings);
            let in_path_list = case.get("in_path").map(strings).unwrap_or_default();
            let found = resolve(
                config.as_deref(),
                case.get("visual").and_then(|v| v.as_str()),
                case.get("env_editor").and_then(|v| v.as_str()),
                &|p| in_path_list.iter().any(|x| x == p),
            );
            assert_eq!(found, case.get("expected").map(strings), "cas {name}");
        }
    }

    #[test]
    fn shared_fixtures_argv_and_shell_line() {
        for case in cases("argv") {
            let name = case["name"].as_str().unwrap();
            let argv = build_argv(&strings(&case["editor"]), &target(&case));
            assert_eq!(argv, strings(&case["argv"]), "cas {name}");
            assert_eq!(shell_line(&argv), case["shell"].as_str().unwrap(), "cas {name}");
        }
    }

    #[test]
    fn shared_fixtures_reuse() {
        for case in cases("reuse") {
            let name = case["name"].as_str().unwrap();
            let editor = strings(&case["editor"]);
            let expected = case.get("expected").and_then(|v| v.as_str()).map(String::from);
            assert_eq!(reuse_command(&editor, &target(&case)), expected, "cas {name}");
            assert_eq!(process_names(&editor).to_vec(), strings(&case["names"]), "cas {name}");
        }
    }

    #[test]
    fn shared_fixtures_passthrough() {
        for case in cases("passthrough") {
            let fg = case.get("foreground").and_then(|v| v.as_str());
            assert_eq!(passthrough_keys(fg), case["keys"].as_str().unwrap(), "premier plan {fg:?}");
        }
    }

    #[test]
    fn shared_fixtures_first_hunk_line() {
        for case in cases("hunk") {
            let name = case["name"].as_str().unwrap();
            let expected = case.get("line").and_then(|v| v.as_integer()).map(|n| n as usize);
            assert_eq!(first_hunk_line(case["diff"].as_str().unwrap()), expected, "cas {name}");
        }
    }

    #[test]
    fn shared_fixtures_distro() {
        for case in cases("distro") {
            let name = case["name"].as_str().unwrap();
            let expected = case.get("expected").and_then(|v| v.as_str()).map(String::from);
            assert_eq!(distro_from_os_release(case["text"].as_str().unwrap()), expected, "cas {name}");
        }
    }

    #[test]
    fn shared_fixtures_install() {
        for case in cases("install") {
            let name = case["name"].as_str().unwrap();
            let distro = case.get("distro").and_then(|v| v.as_str());
            let expected = case.get("command").and_then(|v| v.as_str());
            assert_eq!(helix_install_hint(distro), expected, "cas {name}");
        }
    }

    #[test]
    fn shared_fixtures_helix_download() {
        for case in cases("helix_asset") {
            let name = case["name"].as_str().unwrap();
            let got = helix_asset(case["arch"].as_str().unwrap());
            match case.get("asset").and_then(|v| v.as_str()) {
                Some(asset) => {
                    let (a, sum, size) = got.unwrap_or_else(|| panic!("cas {name} : archive attendue"));
                    assert_eq!(a, asset, "cas {name}");
                    assert_eq!(sum, case["sha256"].as_str().unwrap(), "cas {name}");
                    assert_eq!(size, case["size"].as_integer().unwrap() as u64, "cas {name}");
                    assert_eq!(helix_url(&a), case["url"].as_str().unwrap(), "cas {name}");
                }
                None => assert!(got.is_none(), "cas {name}"),
            }
        }
        for case in cases("helix_dir") {
            let name = case["name"].as_str().unwrap();
            let dir = managed_helix_dir(case.get("data_home").and_then(|v| v.as_str()), case["home"].as_str().unwrap());
            assert_eq!(dir, PathBuf::from(case["expected"].as_str().unwrap()), "cas {name}");
        }
        for case in cases("managed") {
            let name = case["name"].as_str().unwrap();
            let in_path_list = strings(&case["in_path"]);
            let check = |p: &str| in_path_list.iter().any(|x| x == p);
            let resolved = case.get("resolved").map(strings);
            let managed = case.get("managed").and_then(|v| v.as_str());
            let expected = case.get("expected").map(strings);
            assert_eq!(with_managed_helix(resolved, managed, &check), expected, "cas {name}");
        }
    }

    #[test]
    fn shared_fixtures_helix_theme() {
        for case in cases("helix_theme") {
            let name = case["name"].as_str().unwrap();
            let managed = case.get("managed").and_then(|v| v.as_str());
            let user_config = case.get("user_config").and_then(|v| v.as_bool()).unwrap_or(false);
            let got = with_helix_theme(strings(&case["argv"]), managed, user_config);
            assert_eq!(got, strings(&case["expected"]), "cas {name}");
        }
        let files = &fixtures()["helix_files"];
        assert_eq!(HELIX_CONFIG, files["config"].as_str().unwrap());
        let theme: toml::Table = HELIX_THEME.parse().expect("thème Helix lisible");
        assert!(theme.len() > 40, "thème Helix complet");
        for case in cases("helix_user_config") {
            let name = case["name"].as_str().unwrap();
            let got = user_helix_config(case.get("config_home").and_then(|v| v.as_str()), case["home"].as_str().unwrap());
            assert_eq!(got, PathBuf::from(case["expected"].as_str().unwrap()), "cas {name}");
        }
    }

    #[test]
    fn shared_fixtures_nano_defaults() {
        for case in cases("nano_defaults") {
            let name = case["name"].as_str().unwrap();
            let user_config = case.get("user_config").and_then(|v| v.as_bool()).unwrap_or(false);
            let got = with_nano_defaults(strings(&case["argv"]), user_config);
            assert_eq!(got, strings(&case["expected"]), "cas {name}");
        }
        for case in cases("nano_user_configs") {
            let name = case["name"].as_str().unwrap();
            let got = user_nano_configs(case.get("config_home").and_then(|v| v.as_str()), case["home"].as_str().unwrap());
            let expected: Vec<PathBuf> = strings(&case["expected"]).into_iter().map(PathBuf::from).collect();
            assert_eq!(got.to_vec(), expected, "cas {name}");
        }
        for case in cases("resolve_managed") {
            let name = case["name"].as_str().unwrap();
            let config = case.get("config").map(strings);
            let in_path_list = case.get("in_path").map(strings).unwrap_or_default();
            let got = resolve_with_managed(
                config.as_deref(),
                case.get("visual").and_then(|v| v.as_str()),
                case.get("env_editor").and_then(|v| v.as_str()),
                case.get("managed").and_then(|v| v.as_str()),
                &|p| in_path_list.iter().any(|x| x == p),
            );
            assert_eq!(got, case.get("expected").map(strings), "cas {name}");
        }
        for case in cases("nano_multibuffer") {
            let name = case["name"].as_str().unwrap();
            let got = with_nano_multibuffer(strings(&case["argv"]), case["reuse"].as_bool().unwrap());
            assert_eq!(got, strings(&case["expected"]), "cas {name}");
        }
        for case in cases("reuse_nano") {
            let name = case["name"].as_str().unwrap();
            let got = nano_reuse_steps(&strings(&case["editor"]), &target(&case), case["same_file"].as_bool().unwrap());
            let expected = case.get("steps").map(|v| strings(v).into_iter().map(String::into_bytes).collect::<Vec<_>>());
            assert_eq!(got, expected, "cas {name}");
        }
        for case in cases("nano_title") {
            let name = case["name"].as_str().unwrap();
            let got = nano_title_shows(case["title"].as_str().unwrap(), case["file"].as_str().unwrap());
            assert_eq!(got, case["expected"].as_bool().unwrap(), "cas {name}");
        }
        assert_eq!(process_names(&["nano".to_string()]), &["nano"]);
    }

    #[test]
    fn command_hint_known_and_unknown() {
        assert!(command_hint("nano").is_some_and(|h| h.contains("Ctrl+S")));
        assert!(command_hint("/usr/bin/nano -l").is_some_and(|h| h.contains("Ctrl+S")));
        assert!(command_hint("hx").is_some_and(|h| h.contains(":wq")));
        assert!(command_hint("/opt/helix").is_some_and(|h| h.contains(":wq")));
        assert!(command_hint("nvim").is_some_and(|h| h.contains(":wq")));
        assert!(command_hint("micro").is_some_and(|h| h.contains("Ctrl+Q")));
        assert!(command_hint("emacs").is_some_and(|h| h.contains("Ctrl+X")));
        assert!(command_hint("kak").is_some_and(|h| h.contains(":wq")));
        assert!(command_hint("joe").is_none());
        assert!(command_hint("   ").is_none());
    }

    #[test]
    fn in_path_finds_sh_and_rejects_missing() {
        assert!(in_path("sh"));
        assert!(!in_path("sidetty-programme-introuvable"));
        assert!(in_path("/bin/sh"));
        assert!(!in_path("/nonexistent/hx"));
    }
}
