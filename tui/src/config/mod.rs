//! Réglages utilisateur lus depuis `~/.config/sidetty/config.toml` (partagé avec la version GTK).

pub mod setup;
pub mod state;
pub mod themes;

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::i18n;
use crate::util::config_dir;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

const DEFAULT_SCROLLBACK: usize = 10_000;
const DEFAULT_POLL_SECS: u64 = 3;
const MAX_POLL_SECS: u64 = 3600;
const DEFAULT_AGENTS_RETENTION_DAYS: u64 = 7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub font: Option<String>,
    pub scrollback: usize,
    pub shell: Option<String>,
    pub poll_interval: Duration,
    pub commit_message_command: Option<Vec<String>>,
    pub language: Option<String>,
    pub agents: bool,
    pub agents_retention_days: u64,
    pub restore_session: bool,
    pub notifications: Notifications,
    /// Éditeur choisi dans `editor` (None = $VISUAL, $EDITOR ou Helix, voir `editor::resolve`).
    pub editor: Option<Vec<String>>,
    pub editor_placement: Placement,
    pub editor_reuse: bool,
    pub path_links: PathLinks,
    /// Coloration syntaxique de l'aperçu (moteur de bat) ; `false` = texte brut.
    pub syntax_highlight: bool,
    /// sidetty télécharge Helix quand il manque ; `false` = commande d'installation du système.
    pub helix_download: bool,
    /// Diffs côte à côte (avant | après) quand la place le permet ; `false` = une colonne.
    pub diff_side_by_side: bool,
    pub commands: Vec<UserCommand>,
    pub worktree_prefill: Option<String>,
    /// Vérifie une fois par jour si une nouvelle version est publiée.
    pub check_updates: bool,
    /// sidetty-tui lancé depuis un terminal de sidetty : demander, le lancer dans ce terminal ou
    /// dans sa propre fenêtre.
    pub nested_launch: NestedPolicy,
}

pub use crate::launch::nested::Policy as NestedPolicy;

/// Commande personnalisée déclarée dans `[[commands]]` (`config.toml`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserCommand {
    pub name: String,
    pub run: String,
    pub placement: Placement,
}

/// Où s'ouvre un programme lancé par sidetty (éditeur, commande personnalisée).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Placement {
    #[default]
    Split,
    Tab,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notifications {
    Active,
    All,
    Off,
}

impl Notifications {
    pub fn allows(self, active: bool) -> bool {
        self == Self::All || (self == Self::Active && active)
    }
}

/// Ce que fait un `Ctrl+clic` (ou une étiquette) sur un chemin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PathLinks {
    #[default]
    Preview,
    Editor,
}

/// Lit une valeur parmi `choices` ; avertit et renvoie le défaut si elle est inconnue
/// (`unknown` : message marqué par `n_`, avec `{val}`).
fn parse_choice<T: Copy>(table: &toml::Table, key: &str, choices: &[(&str, T)], default: T, unknown: &'static str, warnings: &mut Vec<String>) -> T {
    let Some(value) = table.get(key) else { return default };
    let text = match value {
        toml::Value::String(s) => s.trim().to_ascii_lowercase(),
        other => other.to_string(),
    };
    match choices.iter().find(|(name, _)| *name == text) {
        Some((_, v)) => *v,
        None => {
            warnings.push(i18n::tr(unknown).replace("{val}", &text));
            default
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            font: None,
            scrollback: DEFAULT_SCROLLBACK,
            shell: None,
            poll_interval: Duration::from_secs(DEFAULT_POLL_SECS),
            commit_message_command: None,
            language: None,
            agents: true,
            agents_retention_days: DEFAULT_AGENTS_RETENTION_DAYS,
            restore_session: true,
            notifications: Notifications::Active,
            editor: None,
            editor_placement: Placement::Split,
            editor_reuse: true,
            path_links: PathLinks::Preview,
            syntax_highlight: true,
            helix_download: true,
            diff_side_by_side: true,
            commands: Vec::new(),
            worktree_prefill: None,
            check_updates: true,
            nested_launch: NestedPolicy::Ask,
        }
    }
}

/// Découpe une ligne de commande à la manière de Python `shlex.split` (sans shell).
pub fn split_command(input: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_token {
                    args.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            '\'' => {
                in_token = true;
                let mut closed = false;
                for ch in chars.by_ref() {
                    if ch == '\'' {
                        closed = true;
                        break;
                    }
                    current.push(ch);
                }
                if !closed {
                    return Err(i18n::tr("guillemet simple non fermé").into());
                }
            }
            '"' => {
                in_token = true;
                let mut closed = false;
                while let Some(ch) = chars.next() {
                    match ch {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '\\' => match chars.next() {
                            Some('\n') => {}
                            Some(esc @ ('"' | '\\' | '$' | '`')) => current.push(esc),
                            Some(other) => {
                                current.push('\\');
                                current.push(other);
                            }
                            None => break,
                        },
                        other => current.push(other),
                    }
                }
                if !closed {
                    return Err(i18n::tr("guillemet double non fermé").into());
                }
            }
            '\\' => match chars.next() {
                Some('\n') => {}
                Some(esc) => {
                    in_token = true;
                    current.push(esc);
                }
                None => return Err(i18n::tr("caractère échappé manquant après '\\'").into()),
            },
            other => {
                in_token = true;
                current.push(other);
            }
        }
    }
    if in_token {
        args.push(current);
    }
    Ok(args)
}

/// Analyse le contenu TOML de `config.toml` de façon tolérante, clé par clé.
/// Renvoie aussi un avertissement quand une clé reconnue est inutilisable.
pub fn parse(content: &str) -> Result<(Settings, Option<String>), String> {
    let table: toml::Table = content.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
    let mut settings = Settings::default();
    let mut warnings: Vec<String> = Vec::new();

    if let Some(s) = table.get("font").and_then(|v| v.as_str()) {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            settings.font = Some(trimmed.to_string());
        }
    }

    // 0 vaut « valeur par défaut », comme `int(… or 10000)` côté GTK.
    if let Some(n) = table.get("scrollback").and_then(|v| v.as_integer()) {
        if let Ok(lines @ 1..) = usize::try_from(n) {
            settings.scrollback = lines;
        }
    }

    if let Some(s) = table.get("shell").and_then(|v| v.as_str()) {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            settings.shell = Some(trimmed.to_string());
        }
    }

    // Même règle que GTK : 0 = valeur par défaut, sinon borné entre 1 s et `MAX_POLL_SECS`.
    if let Some(n) = table.get("poll_interval").and_then(|v| v.as_integer()) {
        if n != 0 {
            settings.poll_interval = Duration::from_secs(n.clamp(1, MAX_POLL_SECS as i64) as u64);
        }
    }

    match table.get("language") {
        Some(toml::Value::String(s)) => {
            let trimmed = s.trim();
            match trimmed.to_ascii_lowercase().as_str() {
                "" | "auto" => {}
                "fr" => settings.language = Some("fr".into()),
                "en" => settings.language = Some("en".into()),
                _ => warnings.push(i18n::trf("language inconnu (« {val} ») : utilisation de « auto »", &[("val", trimmed)])),
            }
        }
        Some(_) => warnings.push(i18n::tr("language invalide : utilisation de « auto »").into()),
        None => {}
    }

    match table.get("commit_message_command") {
        Some(toml::Value::String(s)) => match split_command(s) {
            Ok(argv) if !argv.is_empty() => settings.commit_message_command = Some(argv),
            Ok(_) => {}
            Err(e) => warnings.push(i18n::trf("commit_message_command ignorée : {err}", &[("err", &e)])),
        },
        Some(toml::Value::Array(arr)) => {
            let argv: Option<Vec<String>> = arr.iter().map(|v| v.as_str().map(String::from)).collect();
            if let Some(argv) = argv.filter(|a| !a.is_empty()) {
                settings.commit_message_command = Some(argv);
            }
        }
        _ => {}
    }

    if let Some(b) = table.get("agents").and_then(|v| v.as_bool()) {
        settings.agents = b;
    }

    if let Some(n) = table.get("agents_retention_days").and_then(|v| v.as_integer()) {
        if let Ok(days @ 1..) = u64::try_from(n) {
            settings.agents_retention_days = days;
        }
    }

    if let Some(b) = table.get("restore_session").and_then(|v| v.as_bool()) {
        settings.restore_session = b;
    }

    match table.get("editor") {
        Some(toml::Value::String(s)) => match split_command(s) {
            Ok(argv) if !argv.is_empty() => settings.editor = Some(argv),
            Ok(_) => {}
            Err(e) => warnings.push(i18n::trf("editor ignoré : {err}", &[("err", &e)])),
        },
        Some(toml::Value::Array(arr)) => {
            let argv: Option<Vec<String>> = arr.iter().map(|v| v.as_str().map(String::from)).collect();
            match argv {
                Some(argv) if argv.iter().any(|a| !a.trim().is_empty()) => settings.editor = Some(argv),
                Some(_) => {}
                None => warnings.push(i18n::tr("editor invalide : utilisation de l'éditeur par défaut").into()),
            }
        }
        Some(_) => warnings.push(i18n::tr("editor invalide : utilisation de l'éditeur par défaut").into()),
        None => {}
    }

    settings.editor_placement = parse_choice(
        &table,
        "editor_placement",
        &[("split", Placement::Split), ("tab", Placement::Tab)],
        Placement::Split,
        i18n::n_("editor_placement inconnu (« {val} ») : utilisation de « split »"),
        &mut warnings,
    );

    if let Some(b) = table.get("editor_reuse").and_then(|v| v.as_bool()) {
        settings.editor_reuse = b;
    }
    if let Some(b) = table.get("syntax_highlight").and_then(|v| v.as_bool()) {
        settings.syntax_highlight = b;
    }
    if let Some(b) = table.get("helix_download").and_then(|v| v.as_bool()) {
        settings.helix_download = b;
    }
    if let Some(b) = table.get("diff_side_by_side").and_then(|v| v.as_bool()) {
        settings.diff_side_by_side = b;
    }

    settings.notifications = parse_choice(
        &table,
        "notifications",
        &[("active", Notifications::Active), ("all", Notifications::All), ("off", Notifications::Off)],
        Notifications::Active,
        i18n::n_("notifications inconnu (« {val} ») : utilisation de « active »"),
        &mut warnings,
    );

    settings.path_links = parse_choice(
        &table,
        "path_links",
        &[("preview", PathLinks::Preview), ("editor", PathLinks::Editor)],
        PathLinks::Preview,
        i18n::n_("path_links inconnu (« {val} ») : utilisation de « preview »"),
        &mut warnings,
    );

    match table.get("commands") {
        Some(toml::Value::Array(arr)) => {
            for (idx, item) in arr.iter().enumerate() {
                let n = (idx + 1).to_string();
                let Some(entry) = item.as_table() else {
                    warnings.push(i18n::trf(
                        "commande n° {n} ignorée : {err}",
                        &[("n", &n), ("err", i18n::tr("table attendue"))],
                    ));
                    continue;
                };
                let name = match entry.get("name") {
                    Some(toml::Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
                    _ => {
                        warnings.push(i18n::trf(
                            "commande n° {n} ignorée : {err}",
                            &[("n", &n), ("err", i18n::tr("name manquant ou invalide"))],
                        ));
                        continue;
                    }
                };
                let run = match entry.get("run") {
                    Some(toml::Value::String(s)) if !s.trim().is_empty() => s.clone(),
                    _ => {
                        warnings.push(i18n::trf(
                            "commande n° {n} ignorée : {err}",
                            &[("n", &n), ("err", i18n::tr("run manquant ou invalide"))],
                        ));
                        continue;
                    }
                };
                let placement = match entry.get("placement") {
                    None => Placement::Tab,
                    Some(value) => {
                        let text = match value {
                            toml::Value::String(s) => s.trim().to_ascii_lowercase(),
                            other => other.to_string(),
                        };
                        match text.as_str() {
                            "tab" => Placement::Tab,
                            "split" => Placement::Split,
                            _ => {
                                warnings.push(i18n::trf(
                                    "commande n° {n} : placement inconnu (« {val} ») : utilisation de « tab »",
                                    &[("n", &n), ("val", &text)],
                                ));
                                Placement::Tab
                            }
                        }
                    }
                };
                settings.commands.push(UserCommand { name, run, placement });
            }
        }
        Some(_) => warnings.push(i18n::tr("commands invalide : tableau [[commands]] attendu").into()),
        None => {}
    }

    match table.get("worktree_prefill") {
        Some(toml::Value::String(s)) => {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                settings.worktree_prefill = Some(trimmed.to_string());
            }
        }
        Some(_) => warnings.push(i18n::tr("worktree_prefill invalide : chaîne attendue").into()),
        None => {}
    }

    if let Some(b) = table.get("check_updates").and_then(|v| v.as_bool()) {
        settings.check_updates = b;
    }
    settings.nested_launch = parse_choice(
        &table,
        "nested_launch",
        &[("ask", NestedPolicy::Ask), ("here", NestedPolicy::Here), ("window", NestedPolicy::Window)],
        NestedPolicy::Ask,
        i18n::n_("nested_launch inconnu (« {val} ») : utilisation de « ask »"),
        &mut warnings,
    );

    let warning = (!warnings.is_empty()).then(|| warnings.join(" ; "));
    Ok((settings, warning))
}

/// Charge `config.toml`. Fichier absent → valeurs par défaut sans erreur.
/// Fichier illisible ou TOML invalide → valeurs par défaut et message court pour toast.
pub fn load() -> (Settings, Option<String>) {
    let path = config_dir().join("config.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Settings::default(), None),
        Err(e) => return (Settings::default(), Some(i18n::trf("config.toml ignoré : {err}", &[("err", &e.to_string())]))),
    };
    match parse(&text) {
        Ok((settings, warning)) => (settings, warning.map(|w| i18n::trf("config.toml : {msg}", &[("msg", &w)]))),
        Err(e) => (Settings::default(), Some(i18n::trf("config.toml ignoré : {err}", &[("err", &e)]))),
    }
}

/// Résout la cible finale si `path` est un lien symbolique (même si la cible n'existe pas encore).
fn resolve_symlink(path: &Path) -> std::io::Result<PathBuf> {
    if !path.is_symlink() {
        return Ok(path.to_path_buf());
    }
    match path.canonicalize() {
        Ok(p) => Ok(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut cur = path.to_path_buf();
            for _ in 0..40 {
                if !cur.is_symlink() {
                    return Ok(cur);
                }
                let target = fs::read_link(&cur)?;
                cur = if target.is_absolute() {
                    target
                } else {
                    cur.parent().unwrap_or_else(|| Path::new(".")).join(target)
                };
            }
            Err(std::io::Error::other("trop de niveaux de liens symboliques"))
        }
        Err(e) => Err(e),
    }
}

/// Met à jour l'état d'une chaîne multiligne (`"""` / `'''`) et la profondeur de crochets `[…]`
/// sur un morceau de ligne TOML (hors chaînes et commentaires).
fn advance_toml_state(slice: &str, ml_quote: &mut Option<char>, bracket_depth: &mut usize) {
    let bytes = slice.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(q) = *ml_quote {
            if q == '"' && bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            let qb = q as u8;
            if i + 2 < bytes.len() && bytes[i] == qb && bytes[i + 1] == qb && bytes[i + 2] == qb {
                let mut end_q = i + 3;
                while end_q < bytes.len() && end_q < i + 5 && bytes[end_q] == qb {
                    end_q += 1;
                }
                *ml_quote = None;
                i = end_q;
                continue;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'#' => break,
            b'"' => {
                if i + 2 < bytes.len() && bytes[i + 1] == b'"' && bytes[i + 2] == b'"' {
                    *ml_quote = Some('"');
                    i += 3;
                } else {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\\' {
                            i += 2;
                        } else if bytes[i] == b'"' {
                            i += 1;
                            break;
                        } else {
                            i += 1;
                        }
                    }
                }
            }
            b'\'' => {
                if i + 2 < bytes.len() && bytes[i + 1] == b'\'' && bytes[i + 2] == b'\'' {
                    *ml_quote = Some('\'');
                    i += 3;
                } else {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\'' {
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                }
            }
            b'[' => {
                *bracket_depth += 1;
                i += 1;
            }
            b']' => {
                *bracket_depth = bracket_depth.saturating_sub(1);
                i += 1;
            }
            _ => i += 1,
        }
    }
}

/// Indice de la dernière ligne appartenant à la valeur d'une clé débutant à `start_idx`.
fn key_value_end_line(lines: &[String], start_idx: usize, after_eq: &str, limit: usize) -> usize {
    let mut ml_quote = None;
    let mut bracket_depth = 0;
    advance_toml_state(after_eq, &mut ml_quote, &mut bracket_depth);
    let mut end = start_idx;
    while (ml_quote.is_some() || bracket_depth > 0) && end + 1 < limit {
        end += 1;
        advance_toml_state(&lines[end], &mut ml_quote, &mut bracket_depth);
    }
    end
}

/// Vérifie si `line` correspond à `^\s*(<key>|"<key>"|'<key>')\s*=` et renvoie la partie après `=`.
fn match_key_line<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let after_key = if let Some(rest) = trimmed.strip_prefix(key) {
        Some(rest)
    } else if let Some(rest) = trimmed.strip_prefix('"').and_then(|r| r.strip_prefix(key)).and_then(|r| r.strip_prefix('"')) {
        Some(rest)
    } else if let Some(rest) = trimmed.strip_prefix('\'').and_then(|r| r.strip_prefix(key)).and_then(|r| r.strip_prefix('\'')) {
        Some(rest)
    } else {
        None
    }?;
    let rest = after_key.trim_start_matches([' ', '\t']);
    rest.strip_prefix('=')
}

/// Extrait `(espaces_avant_commentaire, "# ...")` hors chaîne (simple ou multiligne).
fn split_trailing_comment(text: &str, mut ml_quote: Option<char>) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(q) = ml_quote {
            if q == '"' && bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            let qb = q as u8;
            if i + 2 < bytes.len() && bytes[i] == qb && bytes[i + 1] == qb && bytes[i + 2] == qb {
                let mut end_q = i + 3;
                while end_q < bytes.len() && end_q < i + 5 && bytes[end_q] == qb {
                    end_q += 1;
                }
                ml_quote = None;
                i = end_q;
                continue;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => {
                if i + 2 < bytes.len() && bytes[i + 1] == b'"' && bytes[i + 2] == b'"' {
                    ml_quote = Some('"');
                    i += 3;
                } else {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\\' {
                            i += 2;
                        } else if bytes[i] == b'"' {
                            i += 1;
                            break;
                        } else {
                            i += 1;
                        }
                    }
                }
            }
            b'\'' => {
                if i + 2 < bytes.len() && bytes[i + 1] == b'\'' && bytes[i + 2] == b'\'' {
                    ml_quote = Some('\'');
                    i += 3;
                } else {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\'' {
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                }
            }
            b'#' => {
                let mut ws_start = i;
                while ws_start > 0 && matches!(bytes[ws_start - 1], b' ' | b'\t') {
                    ws_start -= 1;
                }
                let ws = &text[ws_start..i];
                let comment = &text[i..];
                return Some((if ws.is_empty() { " " } else { ws }, comment));
            }
            _ => i += 1,
        }
    }
    None
}

/// Met à jour (ou retire si `None`) des clés racine dans le texte de `config.toml` sans toucher au reste.
pub fn update_config_text(original: &str, values: &[(&str, Option<&str>)]) -> Result<String, String> {
    let invalid_msg = || i18n::tr("config.toml contient une erreur : tes choix n'y ont pas été enregistrés").to_string();
    if original.parse::<toml::Table>().is_err() {
        return Err(invalid_msg());
    }

    let had_trailing_nl = original.is_empty() || original.ends_with('\n');
    let mut lines: Vec<String> = if original.is_empty() {
        Vec::new()
    } else {
        let trimmed = original.strip_suffix('\n').unwrap_or(original);
        trimmed.split('\n').map(String::from).collect()
    };

    let mut first_table_idx: Option<usize> = None;
    let mut ml_quote: Option<char> = None;
    let mut bracket_depth: usize = 0;
    for (idx, line) in lines.iter().enumerate() {
        if ml_quote.is_none() && bracket_depth == 0 && line.trim_start_matches([' ', '\t']).starts_with('[') {
            first_table_idx = Some(idx);
            break;
        }
        advance_toml_state(line, &mut ml_quote, &mut bracket_depth);
    }

    let mut inserted_at_end = false;
    for &(key, value_opt) in values {
        let limit = first_table_idx.unwrap_or(lines.len());
        let mut found_range: Option<(usize, usize)> = None;
        let mut q: Option<char> = None;
        let mut depth: usize = 0;
        for (idx, line) in lines.iter().enumerate().take(limit) {
            if q.is_none() && depth == 0 {
                if let Some(after_eq) = match_key_line(line, key) {
                    let end_idx = key_value_end_line(&lines, idx, after_eq, limit);
                    found_range = Some((idx, end_idx));
                    break;
                }
            }
            advance_toml_state(line, &mut q, &mut depth);
        }

        match (found_range, value_opt) {
            (Some((start, end)), Some(value)) => {
                let after_start = match_key_line(&lines[start], key).unwrap_or("");
                let (tail, tail_quote) = if start == end {
                    (after_start, None)
                } else {
                    let mut tq = None;
                    let mut td = 0usize;
                    advance_toml_state(after_start, &mut tq, &mut td);
                    for mid in &lines[(start + 1)..end] {
                        advance_toml_state(mid, &mut tq, &mut td);
                    }
                    (lines[end].as_str(), tq)
                };
                let replacement = match split_trailing_comment(tail, tail_quote) {
                    Some((ws, comment)) => format!("{key} = {value}{ws}{comment}"),
                    None => format!("{key} = {value}"),
                };
                lines[start] = replacement;
                if end > start {
                    lines.drain((start + 1)..=end);
                    if let Some(tidx) = first_table_idx {
                        first_table_idx = Some(tidx - (end - start));
                    }
                }
            }
            (Some((start, end)), None) => {
                let removed = end - start + 1;
                lines.drain(start..=end);
                if let Some(tidx) = first_table_idx {
                    first_table_idx = Some(tidx - removed);
                }
            }
            (None, Some(value)) => {
                let new_line = format!("{key} = {value}");
                if let Some(tidx) = first_table_idx {
                    lines.insert(tidx, new_line);
                    first_table_idx = Some(tidx + 1);
                } else {
                    lines.push(new_line);
                    inserted_at_end = true;
                }
            }
            (None, None) => {}
        }
    }

    let mut out = lines.join("\n");
    if !lines.is_empty() && (had_trailing_nl || inserted_at_end) {
        out.push('\n');
    }
    if parse(&out).is_err() {
        return Err(invalid_msg());
    }
    Ok(out)
}

/// Met à jour (ou retire si `None`) de façon atomique des clés racine dans `config.toml`
/// (garde commentaires, tables, liens symboliques et permissions).
pub fn set_config_values(path: &Path, values: &[(&str, Option<&str>)]) -> Result<(), String> {
    let target = resolve_symlink(path).map_err(|e| e.to_string())?;
    let (original, mode) = match fs::metadata(&target) {
        Ok(meta) => {
            let text = fs::read_to_string(&target).map_err(|e| e.to_string())?;
            (text, meta.permissions().mode() & 0o7777)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), 0o644),
        Err(e) => return Err(e.to_string()),
    };

    let updated = update_config_text(&original, values)?;

    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let fname = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "config.toml".into());
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{fname}.sidetty-{}-{seq}.tmp", std::process::id()));

    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true).mode(mode);
    let write = || -> std::io::Result<()> {
        let mut f = opts.open(&tmp)?;
        f.write_all(updated.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
        fs::rename(&tmp, &target)
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_empty_file() {
        let (s, warning) = parse("").unwrap();
        assert_eq!(warning, None);
        assert_eq!(s, Settings::default());
        assert_eq!(s.scrollback, 10_000);
        assert_eq!(s.shell, None);
        assert_eq!(s.poll_interval, Duration::from_secs(3));
        assert_eq!(s.commit_message_command, None);
    }

    #[test]
    fn editor_settings() {
        let (s, warning) = parse(
            r#"
            editor = "hx --vsplit"
            editor_placement = "Tab"
            editor_reuse = false
            path_links = "editor"
            syntax_highlight = false
            helix_download = false
            diff_side_by_side = false
            "#,
        )
        .unwrap();
        assert_eq!(warning, None);
        assert_eq!(s.editor, Some(vec!["hx".into(), "--vsplit".into()]));
        assert_eq!(s.editor_placement, Placement::Tab);
        assert!(!s.editor_reuse);
        assert_eq!(s.path_links, PathLinks::Editor);
        assert!(!s.syntax_highlight);
        assert!(!s.helix_download);
        assert!(!s.diff_side_by_side);

        let s = parse(r#"editor = ["hx", "{file}:{line}"]"#).unwrap().0;
        assert_eq!(s.editor, Some(vec!["hx".into(), "{file}:{line}".into()]));

        // Valeurs vides : défaut sans avertissement.
        let (s, warning) = parse("editor = \"\"\neditor_reuse = \"oui\"").unwrap();
        assert_eq!(warning, None);
        assert_eq!(s, Settings::default());

        // Valeurs invalides : défaut avec avertissement, les autres clés restent lues.
        let (s, warning) = parse("editor = 3\neditor_placement = \"bas\"\npath_links = 1\nscrollback = 42").unwrap();
        assert_eq!(s, Settings { scrollback: 42, ..Settings::default() });
        let warning = warning.unwrap();
        assert!(warning.contains("editor"), "{warning}");
        assert!(warning.contains("bas"), "{warning}");
        assert!(warning.contains("path_links"), "{warning}");
    }

    #[test]
    fn update_and_nested_launch_settings() {
        let s = parse("").unwrap().0;
        assert!(s.check_updates);
        assert_eq!(s.nested_launch, NestedPolicy::Ask);
        let (s, warning) = parse("check_updates = false\nnested_launch = \"Window\"").unwrap();
        assert_eq!(warning, None);
        assert!(!s.check_updates);
        assert_eq!(s.nested_launch, NestedPolicy::Window);
        assert_eq!(parse("nested_launch = \"here\"").unwrap().0.nested_launch, NestedPolicy::Here);
        let (s, warning) = parse("nested_launch = \"toujours\"").unwrap();
        assert_eq!(s.nested_launch, NestedPolicy::Ask);
        assert!(warning.unwrap().contains("toujours"));
    }

    #[test]
    fn commands_settings() {
        let (s, warning) = parse(
            r#"
            [[commands]]
            name = "Docker"
            run = "lazydocker"

            [[commands]]
            name = "  Tests en continu  "
            run = "bacon test | head -n 20"
            placement = "Split"

            [[commands]]
            name = "Logs"
            run = "tail -f app.log && echo ok"
            placement = "tab"
            "#,
        )
        .unwrap();
        assert_eq!(warning, None);
        assert_eq!(
            s.commands,
            vec![
                UserCommand { name: "Docker".into(), run: "lazydocker".into(), placement: Placement::Tab },
                UserCommand {
                    name: "Tests en continu".into(),
                    run: "bacon test | head -n 20".into(),
                    placement: Placement::Split,
                },
                UserCommand {
                    name: "Logs".into(),
                    run: "tail -f app.log && echo ok".into(),
                    placement: Placement::Tab,
                },
            ]
        );

        // Entrées invalides ignorées avec avertissement, placement inconnu replié sur "tab".
        let (s, warning) = parse(
            r#"
            [[commands]]
            run = "missing-name"

            [[commands]]
            name = "Sans run"

            [[commands]]
            name = 123
            run = "bad-name-type"

            [[commands]]
            name = "Run vide"
            run = "   "

            [[commands]]
            name = "Placement inconnu"
            run = "htop"
            placement = "bas"

            [[commands]]
            name = "Valide"
            run = "echo ok"
            "#,
        )
        .unwrap();
        assert_eq!(
            s.commands,
            vec![
                UserCommand { name: "Placement inconnu".into(), run: "htop".into(), placement: Placement::Tab },
                UserCommand { name: "Valide".into(), run: "echo ok".into(), placement: Placement::Tab },
            ]
        );
        let warning = warning.unwrap();
        assert!(warning.contains("commande n° 1 ignorée"), "{warning}");
        assert!(warning.contains("commande n° 2 ignorée"), "{warning}");
        assert!(warning.contains("commande n° 3 ignorée"), "{warning}");
        assert!(warning.contains("commande n° 4 ignorée"), "{warning}");
        assert!(warning.contains("commande n° 5") && warning.contains("bas"), "{warning}");

        // Tableau non-table ou mauvais type racine.
        let (s, warning) = parse(r#"commands = ["echo"]"#).unwrap();
        assert!(s.commands.is_empty());
        assert!(warning.unwrap().contains("commande n° 1 ignorée"));

        let (s, warning) = parse(r#"commands = "echo""#).unwrap();
        assert!(s.commands.is_empty());
        assert!(warning.unwrap().contains("commands"));
    }

    #[test]
    fn valid_keys_and_gtk_keys_ignored() {
        let s = parse(
            r#"
            font = "JetBrains Mono 12"
            theme = "dark"
            scrollback = 5000
            shell = "/usr/bin/zsh"
            poll_interval = 10
            commit_message_command = "codex exec -"
            inconnue = true
            "#,
        )
        .unwrap()
        .0;
        assert_eq!(s.scrollback, 5000);
        assert_eq!(s.shell.as_deref(), Some("/usr/bin/zsh"));
        assert_eq!(s.poll_interval, Duration::from_secs(10));
        assert_eq!(s.commit_message_command, Some(vec!["codex".into(), "exec".into(), "-".into()]));
    }

    #[test]
    fn edge_values_and_wrong_types() {
        let s = parse(
            r#"
            scrollback = -5
            shell = ""
            poll_interval = 0
            commit_message_command = ["llm", "-m", "haiku"]
            "#,
        )
        .unwrap()
        .0;
        assert_eq!(s.scrollback, 10_000);
        assert_eq!(s.shell, None);
        // 0 = valeur par défaut, comme côté GTK.
        assert_eq!(s.poll_interval, Duration::from_secs(3));
        assert_eq!(parse("poll_interval = -2").unwrap().0.poll_interval, Duration::from_secs(1));
        assert_eq!(parse("poll_interval = 5000000000").unwrap().0.poll_interval, Duration::from_secs(MAX_POLL_SECS));
        assert_eq!(s.commit_message_command, Some(vec!["llm".into(), "-m".into(), "haiku".into()]));

        // Types incorrects : gardent le défaut sans invalider les autres clés.
        let s2 = parse(
            r#"
            scrollback = "beaucoup"
            shell = 42
            poll_interval = -3
            commit_message_command = [1, 2]
            "#,
        )
        .unwrap()
        .0;
        // Intervalle négatif ramené à 1 s (`max(1, …)` côté GTK).
        assert_eq!(s2, Settings { poll_interval: Duration::from_secs(1), ..Settings::default() });

        let (s4, warning) = parse("scrollback = 0\ncommit_message_command = \"codex 'exec\"").unwrap();
        assert_eq!(s4, Settings::default());
        assert!(warning.is_some_and(|w| w.contains("commit_message_command")));

        let s3 = parse(
            r#"
            scrollback = "invalide"
            poll_interval = 7
            "#,
        )
        .unwrap()
        .0;
        assert_eq!(s3.scrollback, 10_000);
        assert_eq!(s3.poll_interval, Duration::from_secs(7));
    }

    #[test]
    fn invalid_toml_returns_error() {
        assert!(parse("scrollback = [").is_err());
    }

    #[test]
    fn split_command_cases() {
        assert_eq!(split_command("").unwrap(), Vec::<String>::new());
        assert_eq!(split_command("   \t\n ").unwrap(), Vec::<String>::new());
        assert_eq!(split_command("codex   exec\t-").unwrap(), vec!["codex", "exec", "-"]);
        assert_eq!(
            split_command(r#"cmd 'a b\n' "c \"d\" \$e \`f\\g\x" h\ i"#).unwrap(),
            vec!["cmd", r"a b\n", r#"c "d" $e `f\g\x"#, "h i"]
        );
        assert_eq!(split_command(r#"cmd '' """#).unwrap(), vec!["cmd", "", ""]);
        assert!(split_command("cmd 'non fermé").is_err());
        assert!(split_command("cmd \"non fermé").is_err());
        assert!(split_command("cmd \\").is_err());
    }

    #[test]
    fn language_key_valid_and_unknown() {
        let (s, w) = parse(r#"language = "auto""#).unwrap();
        assert_eq!(s.language, None);
        assert_eq!(w, None);

        let (s, w) = parse(r#"language = "fr""#).unwrap();
        assert_eq!(s.language.as_deref(), Some("fr"));
        assert_eq!(w, None);

        let (s, w) = parse(r#"language = "EN""#).unwrap();
        assert_eq!(s.language.as_deref(), Some("en"));
        assert_eq!(w, None);

        let (s, w) = parse(r#"language = "de""#).unwrap();
        assert_eq!(s.language, None);
        assert!(w.is_some_and(|m| m.contains("language") && m.contains("de")));

        let (s, w) = parse("language = 42").unwrap();
        assert_eq!(s.language, None);
        assert!(w.is_some_and(|m| m.contains("language")));
    }

    #[test]
    fn agents_keys_defaults_valid_and_invalid() {
        let (s, w) = parse("").unwrap();
        assert_eq!(w, None);
        assert!(s.agents);
        assert_eq!(s.agents_retention_days, 7);

        let (s, _) = parse("agents = false\nagents_retention_days = 14").unwrap();
        assert!(!s.agents);
        assert_eq!(s.agents_retention_days, 14);

        // Valeurs invalides ou hors bornes : gardent les défauts.
        let (s, _) = parse("agents = \"oui\"\nagents_retention_days = 0").unwrap();
        assert!(s.agents);
        assert_eq!(s.agents_retention_days, 7);

        let (s, _) = parse("agents_retention_days = -3").unwrap();
        assert_eq!(s.agents_retention_days, 7);
    }

    #[test]
    fn notification_modes() {
        for (value, expected) in [("active", Notifications::Active), (" ALL ", Notifications::All), ("off", Notifications::Off)] {
            let (settings, warning) = parse(&format!("notifications = \"{value}\"")).unwrap();
            assert_eq!(settings.notifications, expected);
            assert!(warning.is_none());
        }
        let (settings, warning) = parse("notifications = false").unwrap();
        assert_eq!(settings.notifications, Notifications::Active);
        assert!(warning.is_some());
    }

    #[test]
    fn restore_session_key_defaults_valid_and_invalid() {
        let (s, w) = parse("").unwrap();
        assert_eq!(w, None);
        assert!(s.restore_session);

        let (s, _) = parse("restore_session = false").unwrap();
        assert!(!s.restore_session);

        let (s, _) = parse("restore_session = true").unwrap();
        assert!(s.restore_session);

        // Type invalide : garde la valeur par défaut sans erreur.
        let (s, _) = parse("restore_session = \"non\"").unwrap();
        assert!(s.restore_session);

        let (s, _) = parse("restore_session = 0").unwrap();
        assert!(s.restore_session);
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let id = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("sidetty-config-{tag}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn set_config_values_shared_fixtures_and_idempotence() {
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/config");
        let cases_raw = fs::read_to_string(fixtures.join("cases.toml")).expect("cases.toml manquant");
        let cases_tbl: toml::Table = cases_raw.parse().expect("cases.toml invalide");
        let cases = cases_tbl.get("case").and_then(|v| v.as_array()).expect("tableau [[case]] manquant");
        assert!(cases.len() >= 10);

        for case in cases {
            let tbl = case.as_table().unwrap();
            let name = tbl.get("name").and_then(|v| v.as_str()).unwrap();
            let missing = tbl.get("missing").and_then(|v| v.as_bool()).unwrap_or(false);
            let expect_error = tbl.get("expect_error").and_then(|v| v.as_bool()).unwrap_or(false);
            let mut pairs_owned: Vec<(String, Option<String>)> = tbl
                .get("values")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|pair| {
                            let p = pair.as_array().unwrap();
                            (p[0].as_str().unwrap().to_string(), Some(p[1].as_str().unwrap().to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if let Some(rem) = tbl.get("remove").and_then(|v| v.as_array()) {
                for key in rem {
                    pairs_owned.push((key.as_str().unwrap().to_string(), None));
                }
            }
            let pairs: Vec<(&str, Option<&str>)> = pairs_owned.iter().map(|(k, v)| (k.as_str(), v.as_deref())).collect();

            let tmp = TempDir::new(name);
            let target = tmp.0.join("nested").join("config.toml");
            let original = if missing {
                None
            } else {
                let in_name = tbl.get("input").and_then(|v| v.as_str()).unwrap();
                let content = fs::read_to_string(fixtures.join(in_name)).unwrap();
                fs::create_dir_all(target.parent().unwrap()).unwrap();
                fs::write(&target, &content).unwrap();
                Some(content)
            };

            let res = set_config_values(&target, &pairs);
            if expect_error {
                assert!(res.is_err(), "cas {name} : erreur attendue");
                if let Some(orig) = original {
                    assert_eq!(fs::read_to_string(&target).unwrap(), orig, "cas {name} : fichier modifié malgré erreur");
                }
            } else {
                res.unwrap_or_else(|e| panic!("cas {name} : échec inattendu : {e}"));
                let exp_name = tbl.get("expected").and_then(|v| v.as_str()).unwrap();
                let expected = fs::read_to_string(fixtures.join(exp_name)).unwrap();
                assert_eq!(fs::read_to_string(&target).unwrap(), expected, "cas {name} : contenu différent");

                // Idempotence : appliquer deux fois ne change plus rien.
                set_config_values(&target, &pairs).unwrap();
                assert_eq!(fs::read_to_string(&target).unwrap(), expected, "cas {name} : non idempotent");
            }
        }
    }

    #[test]
    fn set_config_values_preserves_symlink_and_mode() {
        let tmp = TempDir::new("symlink-mode");

        // Création : mode 0644.
        let fresh = tmp.0.join("sub").join("config.toml");
        set_config_values(&fresh, &[("language", Some("\"en\""))]).unwrap();
        let created_mode = fs::metadata(&fresh).unwrap().permissions().mode() & 0o777;
        assert_eq!(created_mode, 0o644);

        // Fichier existant en mode 0600 à travers un lien symbolique : cible mise à jour,
        // lien conservé et mode 0600 préservé.
        let real_file = tmp.0.join("dotfiles-config.toml");
        fs::write(&real_file, "scrollback = 2000\n").unwrap();
        fs::set_permissions(&real_file, fs::Permissions::from_mode(0o600)).unwrap();
        let link = tmp.0.join("config.toml");
        std::os::unix::fs::symlink(&real_file, &link).unwrap();

        set_config_values(&link, &[("language", Some("\"fr\"")), ("agents", Some("false"))]).unwrap();
        assert!(link.is_symlink(), "le lien symbolique doit rester un lien");
        let mode = fs::metadata(&real_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let text = fs::read_to_string(&real_file).unwrap();
        assert_eq!(text, "scrollback = 2000\nlanguage = \"fr\"\nagents = false\n");
    }

    #[test]
    fn parse_worktree_prefill() {
        let (s, warn) = parse("").unwrap();
        assert_eq!(s.worktree_prefill, None);
        assert!(warn.is_none());

        let (s, warn) = parse("worktree_prefill = \"  claude  \"\n").unwrap();
        assert_eq!(s.worktree_prefill.as_deref(), Some("claude"));
        assert!(warn.is_none());

        let (s, warn) = parse("worktree_prefill = \"   \"\n").unwrap();
        assert_eq!(s.worktree_prefill, None);
        assert!(warn.is_none());

        let (s, warn) = parse("worktree_prefill = 42\n").unwrap();
        assert_eq!(s.worktree_prefill, None);
        assert!(warn.unwrap().contains("worktree_prefill"));
    }
}
