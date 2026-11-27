//! Petits utilitaires : chemins, dates relatives, environnement, presse-papiers.

use std::env;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::i18n;

/// Variables héritées d'une session d'outil (Claude Code, Cursor, VS Code…) qui
/// perturberaient les shells ouverts dans Sidetty (`claude` refuse par exemple de
/// démarrer s'il croit tourner dans une autre session Claude Code).
const SCRUB_EXACT: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "ELECTRON_RUN_AS_NODE",
];

pub fn scrub_environment() {
    for (key, value) in env::vars_os() {
        let Some(key) = key.to_str() else { continue };
        let remove = SCRUB_EXACT.contains(&key)
            || key.starts_with("VSCODE_")
            || key.starts_with("CURSOR_")
            || (key == "GIT_ASKPASS" && {
                let v = value.to_string_lossy().to_lowercase();
                v.contains("code") || v.contains("cursor")
            });
        if remove {
            // SAFETY : appelé au démarrage, avant la création de tout thread.
            unsafe { env::remove_var(key) };
        }
    }
}

pub fn home_dir() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn config_dir() -> PathBuf {
    if let Some(dir) = env::var_os("SIDETTY_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
        .join("sidetty")
}

pub fn shorten_home(path: &Path) -> String {
    let home = home_dir();
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

pub fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// « 5 min », « 3 h », « 2 j »… (forme courte, pour les colonnes étroites).
pub fn relative_short(ts: i64) -> String {
    let delta = (now_secs() - ts).max(0) as u64;
    let minutes = delta / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    if minutes < 1 {
        i18n::tr("<1 min").into()
    } else if minutes < 60 {
        i18n::tr_n("{n} min", "{n} min", minutes, &[])
    } else if hours < 24 {
        i18n::tr_n("{n} h", "{n} h", hours, &[])
    } else if days < 30 {
        i18n::tr_n("{n} j", "{n} j", days, &[])
    } else if days < 365 {
        i18n::tr_n("{n} mois", "{n} mois", days / 30, &[])
    } else {
        i18n::tr_n("{n} an", "{n} an", days / 365, &[])
    }
}

/// Copie du texte : presse-papiers du bureau (X11/XWayland), sinon OSC 52.
pub fn copy_to_clipboard(text: &str, holder: &mut Option<arboard::Clipboard>) {
    if holder.is_none() {
        *holder = arboard::Clipboard::new().ok();
    }
    if let Some(clipboard) = holder.as_mut() {
        if clipboard.set_text(text.to_owned()).is_ok() {
            return;
        }
    }
    // Repli : demande au terminal hôte de copier (OSC 52), s'il le permet.
    use std::io::Write;
    let encoded = base64(text.as_bytes());
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]52;c;{encoded}\x07");
    let _ = out.flush();
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Dossiers qui commencent par `prefix` (complétion avec Tab dans « ajouter un projet »).
pub fn complete_dir(input: &str) -> Option<String> {
    let expanded = if let Some(rest) = input.strip_prefix('~') {
        format!("{}{}", home_dir().display(), rest)
    } else {
        input.to_owned()
    };
    let (dir, partial) = match expanded.rfind('/') {
        Some(i) => (&expanded[..=i], &expanded[i + 1..]),
        None => ("./", expanded.as_str()),
    };
    let mut matches: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.starts_with(partial) && (!name.starts_with('.') || partial.starts_with('.')))
        .collect();
    matches.sort();
    let first = matches.first()?;
    // Plus long préfixe commun.
    let mut common = first.clone();
    for m in &matches[1..] {
        while !m.starts_with(&common) {
            common.pop();
        }
    }
    let mut completed = format!("{dir}{common}");
    if matches.len() == 1 {
        completed.push('/');
    }
    if input.starts_with('~') {
        let home = home_dir().display().to_string();
        if let Some(rest) = completed.strip_prefix(&home) {
            completed = format!("~{rest}");
        }
    }
    Some(completed)
}

pub fn expand_path(input: &str) -> PathBuf {
    let trimmed = input.trim();
    if let Some(rest) = trimmed.strip_prefix('~') {
        PathBuf::from(format!("{}{}", home_dir().display(), rest))
    } else {
        PathBuf::from(trimmed)
    }
}
