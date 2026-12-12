//! Petits utilitaires : chemins, dates relatives, environnement, presse-papiers.

use std::env;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::i18n;

static IN_WINDOW_MODE: AtomicBool = AtomicBool::new(false);

/// `notify-send` qui attendent le clic sur leur notification, un au plus par clé (un projet).
/// Un processus n'est attendu (`wait`) qu'une fois sorti de cette liste : son PID reste à lui tant
/// qu'il y est, et le signal de `withdraw_locked` ne peut pas toucher un autre processus.
static PENDING_NOTIFICATIONS: Mutex<Vec<(PathBuf, u64, std::process::Child)>> = Mutex::new(Vec::new());
static NEXT_NOTIFICATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn pending_notifications() -> std::sync::MutexGuard<'static, Vec<(PathBuf, u64, std::process::Child)>> {
    PENDING_NOTIFICATIONS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Le bouton (`--action`) n'existe que depuis libnotify 0.7.10 : Ubuntu 22.04 et Debian 11 ont
/// la 0.7.9, dont `notify-send` refuserait l'option et n'afficherait rien.
fn notify_send_has_actions() -> bool {
    static HAS_ACTIONS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS_ACTIONS.get_or_init(|| {
        std::process::Command::new("notify-send")
            .arg("--help")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("--action"))
    })
}

/// Envoie une notification du bureau avec `notify-send` et un bouton `action_label`, à la place
/// de celle encore ouverte pour la même clé `key` (un projet). Rien en SSH (elle s'afficherait
/// sur la machine distante) ni sans session de bureau. Attend que la notification soit fermée :
/// à appeler hors du fil de l'interface. Vrai si elle a été cliquée.
pub fn desktop_notify(key: &Path, title: &str, body: &str, action_label: &str) -> bool {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let in_ssh = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"].iter().any(|v| env::var_os(v).is_some());
    let has_session = ["DBUS_SESSION_BUS_ADDRESS", "WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|v| env::var_os(v).is_some_and(|x| !x.is_empty()));
    // Les tests n'envoient jamais de vraie notification.
    if in_ssh || !has_session || cfg!(test) {
        return false;
    }
    let mut command = Command::new("notify-send");
    command.args(["--app-name=Sidetty", "--icon=utilities-terminal"]);
    if !notify_send_has_actions() {
        // Sans bouton, `notify-send` rend la main tout de suite : rien à suivre.
        let _ = command.arg("--").arg(title).arg(body).stdin(Stdio::null()).stderr(Stdio::null()).status();
        return false;
    }
    command
        .arg(format!("--action=default={action_label}"))
        .arg("--")
        .arg(title)
        .arg(body)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let (token, mut stdout) = {
        let mut pending = pending_notifications();
        withdraw_locked(&mut pending, Some(key));
        let Ok(mut child) = command.spawn() else { return false };
        let Some(stdout) = child.stdout.take() else {
            reap_in_background(child);
            return false;
        };
        let token = NEXT_NOTIFICATION.fetch_add(1, Ordering::Relaxed);
        pending.push((key.to_path_buf(), token, child));
        (token, stdout)
    };
    // `notify-send` écrit le nom de l'action cliquée, puis se termine (fin du flux).
    let mut out = String::new();
    let _ = stdout.read_to_string(&mut out);
    let mut child = {
        let mut pending = pending_notifications();
        // Retirée entre-temps : celui qui l'a retirée attend le processus.
        let Some(i) = pending.iter().position(|(_, t, _)| *t == token) else { return false };
        pending.remove(i).2
    };
    child.wait().is_ok_and(|s| s.success()) && out.trim() == "default"
}

/// Ferme la notification encore ouverte pour `key` (le projet est de nouveau sous les yeux).
pub fn withdraw_desktop_notification(key: &Path) {
    withdraw_locked(&mut pending_notifications(), Some(key));
}

/// Ferme toutes les notifications encore ouvertes (à la sortie : plus personne pour le clic).
pub fn withdraw_desktop_notifications() {
    withdraw_locked(&mut pending_notifications(), None);
}

fn withdraw_locked(pending: &mut Vec<(PathBuf, u64, std::process::Child)>, key: Option<&Path>) {
    let mut i = 0;
    while i < pending.len() {
        if key.is_some_and(|k| pending[i].0 != k) {
            i += 1;
            continue;
        }
        let (_, _, child) = pending.remove(i);
        // Sur SIGINT, `notify-send` ferme sa notification avant de quitter.
        // SAFETY : le processus n'a pas encore été attendu, son PID est toujours le sien.
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
        reap_in_background(child);
    }
}

fn reap_in_background(mut child: std::process::Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

#[cfg(feature = "window")]
pub fn set_window_mode(enabled: bool) {
    IN_WINDOW_MODE.store(enabled, Ordering::Relaxed);
}

pub fn is_window_mode() -> bool {
    IN_WINDOW_MODE.load(Ordering::Relaxed)
}

#[cfg(feature = "window")]
static WAYLAND_CLIPBOARD: Mutex<Option<smithay_clipboard::Clipboard>> = Mutex::new(None);

/// Initialise le presse-papiers Wayland natif à partir du `*mut wl_display` de `winit`.
///
/// # Safety
/// `display` doit être un `*mut wl_display` valide et le rester jusqu'à l'appel à
/// `clear_wayland_clipboard()`.
#[cfg(feature = "window")]
pub unsafe fn init_wayland_clipboard(display: *mut std::ffi::c_void) {
    let clipboard = unsafe { smithay_clipboard::Clipboard::new(display) };
    if let Ok(mut guard) = WAYLAND_CLIPBOARD.lock() {
        *guard = Some(clipboard);
    }
}

/// Libère le presse-papiers Wayland avant la destruction de la connexion Wayland.
#[cfg(feature = "window")]
pub fn clear_wayland_clipboard() {
    if let Ok(mut guard) = WAYLAND_CLIPBOARD.lock() {
        *guard = None;
    }
}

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
    // Socket de l'instance qui nous a lancés : nos terminaux reçoivent le nôtre.
    "SIDETTY_IPC",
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
        i18n::tr_n("{n} an", "{n} ans", days / 365, &[])
    }
}

/// Copie du texte : presse-papiers Wayland natif (en mode fenêtre), bureau (X11/XWayland), sinon OSC 52.
pub fn copy_to_clipboard(text: &str, holder: &mut Option<arboard::Clipboard>) {
    #[cfg(feature = "window")]
    if let Ok(guard) = WAYLAND_CLIPBOARD.lock() {
        if let Some(cb) = guard.as_ref() {
            cb.store(text);
            return;
        }
    }
    if holder.is_none() {
        *holder = arboard::Clipboard::new().ok();
    }
    if let Some(clipboard) = holder.as_mut() {
        if clipboard.set_text(text.to_owned()).is_ok() {
            return;
        }
    }
    if is_window_mode() {
        return;
    }
    // Repli : demande au terminal hôte de copier (OSC 52), s'il le permet.
    use std::io::Write;
    let encoded = base64(text.as_bytes());
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]52;c;{encoded}\x07");
    let _ = out.flush();
}

/// Lit le texte du presse-papiers Wayland natif ou du bureau (X11/XWayland).
pub fn read_clipboard(holder: &mut Option<arboard::Clipboard>) -> Option<String> {
    #[cfg(feature = "window")]
    if let Ok(guard) = WAYLAND_CLIPBOARD.lock() {
        if let Some(cb) = guard.as_ref() {
            if let Ok(text) = cb.load() {
                return Some(text);
            }
        }
    }
    if holder.is_none() {
        *holder = arboard::Clipboard::new().ok();
    }
    holder.as_mut()?.get_text().ok()
}

/// Met du texte dans la sélection primaire Linux (Wayland natif ou X11/XWayland), sans repli OSC 52.
pub fn set_primary(text: &str, holder: &mut Option<arboard::Clipboard>) {
    #[cfg(feature = "window")]
    if let Ok(guard) = WAYLAND_CLIPBOARD.lock() {
        if let Some(cb) = guard.as_ref() {
            cb.store_primary(text);
            return;
        }
    }
    #[cfg(target_os = "linux")]
    {
        use arboard::{LinuxClipboardKind, SetExtLinux};
        if holder.is_none() {
            *holder = arboard::Clipboard::new().ok();
        }
        if let Some(clipboard) = holder.as_mut() {
            let _ = clipboard.set().clipboard(LinuxClipboardKind::Primary).text(text.to_owned());
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (text, holder);
}

/// Lit le texte de la sélection primaire Linux (Wayland natif ou X11/XWayland).
pub fn read_primary(holder: &mut Option<arboard::Clipboard>) -> Option<String> {
    #[cfg(feature = "window")]
    if let Ok(guard) = WAYLAND_CLIPBOARD.lock() {
        if let Some(cb) = guard.as_ref() {
            if let Ok(text) = cb.load_primary() {
                return Some(text);
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        use arboard::{GetExtLinux, LinuxClipboardKind};
        if holder.is_none() {
            *holder = arboard::Clipboard::new().ok();
        }
        holder.as_mut()?.get().clipboard(LinuxClipboardKind::Primary).text().ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = holder;
        None
    }
}

/// Ouvre un lien avec `xdg-open` sans bloquer l'interface ni laisser de processus zombie.
pub fn open_uri(uri: &str) -> Result<(), String> {
    let uri = uri.trim();
    if uri.is_empty() {
        return Ok(());
    }
    let full = if uri.contains("://") { uri.to_owned() } else { format!("https://{uri}") };
    let mut child = std::process::Command::new("xdg-open")
        .arg(&full)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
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
    let uses_tilde = input == "~" || input.starts_with("~/");
    let expanded = if uses_tilde {
        format!("{}{}", home_dir().display(), &input[1..])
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
        .filter(|e| e.path().is_dir())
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
    if uses_tilde {
        let home = home_dir().display().to_string();
        if let Some(rest) = completed.strip_prefix(&home) {
            completed = format!("~{rest}");
        }
    }
    Some(completed)
}

pub fn expand_path(input: &str) -> PathBuf {
    let trimmed = input.trim();
    if trimmed == "~" {
        home_dir()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        PathBuf::from(trimmed)
    }
}
