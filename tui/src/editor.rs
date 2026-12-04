//! Ouverture d'un fichier dans l'éditeur de l'utilisateur (Helix par défaut).
//!
//! sidetty ne lance pas l'éditeur lui-même : il tape la commande dans un shell neuf du projet,
//! qui garde ainsi l'environnement de l'utilisateur. Ce module ne fait que des calculs purs
//! (choix de l'éditeur, arguments, citation, réutilisation) ; même logique dans
//! `gtk/sidetty/editor.py`, vérifiée par `tests/fixtures/editor/cases.toml`.

use std::path::Path;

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

/// Éditeur à utiliser : réglage `editor`, puis `$VISUAL`, puis `$EDITOR`, puis Helix s'il est
/// dans le `PATH` (`hx`, ou `helix` sous Arch).
pub fn resolve(config: Option<&[String]>, visual: Option<&str>, env_editor: Option<&str>, in_path: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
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
    ["hx", "helix"].into_iter().find(|name| in_path(name)).map(|name| vec![name.to_string()])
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

/// Éditeur résolu avec l'environnement réel du processus.
pub fn resolve_from_env(config: Option<&[String]>) -> Option<Vec<String>> {
    let visual = std::env::var("VISUAL").ok();
    let env_editor = std::env::var("EDITOR").ok();
    resolve(config, visual.as_deref(), env_editor.as_deref(), &in_path)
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
        "nvim" => &["nvim"],
        "vim" => &["vim"],
        "vi" => &["vi", "vim"],
        _ => &[],
    }
}

/// Commande à taper (après Échap, sans Entrée) dans un éditeur déjà ouvert pour y ouvrir
/// `target` ; None si l'éditeur ne s'y prête pas ou si le chemin contient un caractère que
/// la ligne de commande de l'éditeur interpréterait.
pub fn reuse_command(editor: &[String], target: &Target) -> Option<String> {
    let file = &target.file;
    if file.chars().any(|c| c.is_whitespace() || "'\"\\%#|`".contains(c)) {
        return None;
    }
    let name = program_name(editor);
    if is_helix(name) {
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

    fn cases(section: &str) -> Vec<toml::Table> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/editor/cases.toml");
        let raw = fs::read_to_string(path).expect("tests/fixtures/editor/cases.toml manquant");
        let table: toml::Table = raw.parse().expect("cases.toml invalide");
        table[section].as_array().unwrap().iter().map(|c| c.as_table().unwrap().clone()).collect()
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
    fn in_path_finds_sh_and_rejects_missing() {
        assert!(in_path("sh"));
        assert!(!in_path("sidetty-programme-introuvable"));
        assert!(in_path("/bin/sh"));
        assert!(!in_path("/nonexistent/hx"));
    }
}
