//! Détection du mode d'exécution (fenêtre borderless native vs terminal classique),
//! détachement en nouvelle session (`setsid`) et fermeture propre du terminal appelant.

pub mod nested;
pub mod update;

#[cfg(feature = "window")]
use std::env;
#[cfg(feature = "window")]
use std::fs;
#[cfg(feature = "window")]
use std::io::{BufRead, BufReader};
#[cfg(feature = "window")]
use std::os::fd::FromRawFd;
#[cfg(feature = "window")]
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
#[cfg(feature = "window")]
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunMode {
    /// Fenêtre borderless si un affichage graphique local est disponible (hors SSH), sinon TTY.
    Auto,
    /// Force la fenêtre graphique native borderless.
    Window,
    /// Force le mode terminal classique (`crossterm` dans le terminal courant).
    Tty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalClosePolicy {
    /// Ferme le terminal appelant uniquement s'il s'agit d'un shell interactif autonome sans autre tâche.
    Auto,
    /// Ferme explicitement le shell parent dès que la fenêtre est prête (`--replace-terminal`).
    Always,
    /// Ne ferme jamais le terminal appelant (`--keep-terminal`).
    Never,
}

#[derive(Debug)]
pub struct CliOptions {
    pub mode: RunMode,
    #[cfg_attr(not(feature = "window"), allow(dead_code))]
    pub foreground: bool,
    #[cfg_attr(not(feature = "window"), allow(dead_code))]
    pub close_terminal: TerminalClosePolicy,
    #[cfg_attr(not(feature = "window"), allow(dead_code))]
    pub ready_fd: Option<i32>,
    pub dirs: Vec<PathBuf>,
    pub show_help: bool,
    pub show_version: bool,
    pub shell_init: Option<String>,
}

pub fn parse_args(args: &[String]) -> Result<CliOptions, String> {
    let mut opts = CliOptions {
        mode: RunMode::Auto,
        foreground: false,
        close_terminal: TerminalClosePolicy::Auto,
        ready_fd: None,
        dirs: Vec::new(),
        show_help: false,
        show_version: false,
        shell_init: None,
    };

    if args.first().map(String::as_str) == Some("shell-init") {
        let shell = args.get(1).cloned().unwrap_or_else(|| "bash".into());
        opts.shell_init = Some(shell);
        return Ok(opts);
    }

    let mut i = 0;
    let mut after_double_dash = false;
    while i < args.len() {
        let a = &args[i];
        if !after_double_dash {
            match a.as_str() {
                "--" => {
                    after_double_dash = true;
                    i += 1;
                    continue;
                }
                "-h" | "--help" => {
                    opts.show_help = true;
                    i += 1;
                    continue;
                }
                "-V" | "--version" => {
                    opts.show_version = true;
                    i += 1;
                    continue;
                }
                "-t" | "--tty" => {
                    opts.mode = RunMode::Tty;
                    i += 1;
                    continue;
                }
                "-w" | "--window" => {
                    opts.mode = RunMode::Window;
                    i += 1;
                    continue;
                }
                "-f" | "--foreground" => {
                    opts.foreground = true;
                    i += 1;
                    continue;
                }
                "-k" | "--keep-terminal" | "--no-close-terminal" => {
                    opts.close_terminal = TerminalClosePolicy::Never;
                    i += 1;
                    continue;
                }
                "--replace-terminal" => {
                    opts.close_terminal = TerminalClosePolicy::Always;
                    i += 1;
                    continue;
                }
                "--internal-ready-fd" => {
                    let Some(val) = args.get(i + 1) else {
                        return Err("--internal-ready-fd attend un descripteur".into());
                    };
                    let fd: i32 = val.parse().map_err(|_| format!("descripteur invalide : {val}"))?;
                    opts.ready_fd = Some(fd);
                    i += 2;
                    continue;
                }
                other if other.starts_with('-') => {
                    return Err(format!("option inconnue : {other} (essaie --help)"));
                }
                _ => {}
            }
        }
        opts.dirs.push(PathBuf::from(a));
        i += 1;
    }
    Ok(opts)
}

/// Indique si l'environnement courant dispose d'un serveur graphique local (hors SSH).
#[cfg(feature = "window")]
pub fn has_local_display() -> bool {
    let in_ssh = env::var_os("SSH_CONNECTION").is_some()
        || env::var_os("SSH_CLIENT").is_some()
        || env::var_os("SSH_TTY").is_some();
    if in_ssh {
        return false;
    }
    let has_wayland = env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let has_x11 = env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
    has_wayland || has_x11
}

/// Vrai si l'entrée et la sortie standard sont reliées à un terminal interactif.
#[cfg(feature = "window")]
pub fn is_interactive_tty() -> bool {
    unsafe { libc::isatty(libc::STDIN_FILENO) == 1 && libc::isatty(libc::STDOUT_FILENO) == 1 }
}

/// Capture *avant* `scrub_environment()` le contexte du shell parent afin de savoir
/// s'il est sûr de fermer le terminal appelant une fois la fenêtre ouverte.
#[cfg(feature = "window")]
#[derive(Clone, Copy, Debug)]
pub struct CallerContext {
    pub is_tty: bool,
    pub ppid: i32,
    pub safe_to_close_parent: bool,
}

#[cfg(feature = "window")]
impl CallerContext {
    pub fn detect() -> Self {
        let is_tty = is_interactive_tty();
        let ppid = unsafe { libc::getppid() };
        let safe = is_tty && is_safe_standalone_terminal_shell(ppid);
        Self { is_tty, ppid, safe_to_close_parent: safe }
    }
}

#[cfg(feature = "window")]
fn is_safe_standalone_terminal_shell(ppid: i32) -> bool {
    if ppid <= 1 {
        return false;
    }
    // Ne jamais fermer un multiplexeur, une session SSH, un IDE ou Sidetty lui-même.
    const BLOCKED_VARS: &[&str] = &[
        "TMUX",
        "STY",
        "ZELLIJ",
        "ZELLIJ_SESSION_NAME",
        "SSH_CONNECTION",
        "SSH_CLIENT",
        "SSH_TTY",
        "VSCODE_IPC_HOOK_CLI",
        "VSCODE_PID",
        "CURSOR_TRACE_ID",
        "SIDETTY_PROJECT",
        "TERMINAL_EMULATOR",
        "INSIDE_EMACS",
        "NVIM",
        "VIM",
    ];
    for key in BLOCKED_VARS {
        if env::var_os(key).is_some_and(|v| !v.is_empty()) {
            return false;
        }
    }
    if let Ok(tp) = env::var("TERM_PROGRAM") {
        let lower = tp.to_ascii_lowercase();
        if matches!(lower.as_str(), "sidetty" | "vscode" | "cursor" | "zed" | "tmux") {
            return false;
        }
    }

    // Vérifie que le parent direct est bien un shell connu.
    let Some(parent_comm) = read_proc_comm(ppid) else {
        return false;
    };
    const SHELLS: &[&str] = &["bash", "zsh", "fish", "sh", "dash", "ash", "ksh", "mksh", "nu", "elvish", "tcsh", "csh"];
    if !SHELLS.contains(&parent_comm.as_str()) {
        return false;
    }

    // Ne ferme pas le shell si d'autres processus enfants tournent dedans (tâches en arrière-plan).
    let my_pid = std::process::id() as i32;
    if has_other_children(ppid, my_pid) {
        return false;
    }

    // Ne ferme pas si le grand-parent est un autre shell ou un multiplexeur/IDE.
    if let Some(gppid) = read_proc_ppid(ppid) {
        if let Some(gp_comm) = read_proc_comm(gppid) {
            if SHELLS.contains(&gp_comm.as_str())
                || matches!(gp_comm.as_str(), "tmux: server" | "tmux" | "screen" | "zellij" | "sshd" | "code" | "cursor")
            {
                return false;
            }
        }
    }

    true
}

#[cfg(feature = "window")]
fn read_proc_comm(pid: i32) -> Option<String> {
    let raw = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
}

#[cfg(feature = "window")]
fn read_proc_ppid(pid: i32) -> Option<i32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_comm = stat.rsplit_once(')')?.1;
    let mut fields = after_comm.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse::<i32>().ok()
}

#[cfg(feature = "window")]
fn has_other_children(parent_pid: i32, my_pid: i32) -> bool {
    let path = format!("/proc/{parent_pid}/task/{parent_pid}/children");
    if let Ok(text) = fs::read_to_string(path) {
        for tok in text.split_whitespace() {
            if let Ok(child) = tok.parse::<i32>() {
                if child != my_pid {
                    return true;
                }
            }
        }
        return false;
    }
    false
}

/// Résultat d'une tentative de lancement détaché de la fenêtre borderless.
#[cfg(feature = "window")]
pub enum DetachOutcome {
    /// La fenêtre est ouverte et affichée ; le processus lanceur peut se terminer.
    Launched { close_parent: bool },
    /// Échec d'ouverture de la fenêtre graphique (ex. serveur graphique inaccessible).
    Failed(String),
}

/// Lance une nouvelle instance détachée (`setsid`) en mode fenêtre borderless et attend
/// que la fenêtre soit effectivement créée avant de rendre la main (ou fermer le terminal).
#[cfg(feature = "window")]
pub fn spawn_detached_window(dirs: &[PathBuf], caller: CallerContext, policy: TerminalClosePolicy) -> DetachOutcome {
    let exe = match env::current_exe() {
        Ok(p) => p,
        Err(e) => return DetachOutcome::Failed(format!("exécutable introuvable : {e}")),
    };

    // Tube de synchronisation : le fils y écrit "OK\n" dès la fenêtre créée.
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return DetachOutcome::Failed("impossible de créer le tube de démarrage".into());
    }
    let read_fd = fds[0];
    let write_fd = fds[1];

    let mut cmd = Command::new(exe);
    cmd.arg("--window")
        .arg("--foreground")
        .arg("--internal-ready-fd")
        .arg(write_fd.to_string());
    if !dirs.is_empty() {
        cmd.arg("--");
        for d in dirs {
            cmd.arg(d);
        }
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // SAFETY: uniquement des appels async-signal-safe (`setsid`, `fcntl`) dans `pre_exec`.
    unsafe {
        cmd.pre_exec(move || {
            // Détache complètement de la session / du terminal contrôleur parent.
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            // Autorise l'héritage du seul `write_fd` par l'exécutable fils.
            let flags = libc::fcntl(write_fd, libc::F_GETFD);
            if flags == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fcntl(write_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let spawn_res = cmd.spawn();
    // Le parent ferme son extrémité d'écriture tout de suite pour détecter un EOF immédiat si le fils plante.
    unsafe { libc::close(write_fd) };

    let mut child = match spawn_res {
        Ok(c) => c,
        Err(e) => {
            unsafe { libc::close(read_fd) };
            return DetachOutcome::Failed(e.to_string());
        }
    };

    let status_msg = read_ready_with_timeout(read_fd, 5000);
    // `read_ready_with_timeout` ferme `read_fd` en le déposant dans `File::from_raw_fd`.

    match status_msg {
        Ok(line) if line.trim() == "OK" => {
            let close_parent = match policy {
                TerminalClosePolicy::Always => caller.ppid > 1,
                TerminalClosePolicy::Never => false,
                TerminalClosePolicy::Auto => caller.safe_to_close_parent,
            };
            DetachOutcome::Launched { close_parent }
        }
        Ok(line) => {
            let _ = child.try_wait();
            let detail = line.trim().strip_prefix("ERR:").unwrap_or(line.trim());
            let msg = if detail.is_empty() {
                "la fenêtre s'est fermée avant l'affichage".to_string()
            } else {
                detail.to_string()
            };
            DetachOutcome::Failed(msg)
        }
        Err(msg) => {
            let _ = child.try_wait();
            DetachOutcome::Failed(msg)
        }
    }
}

#[cfg(feature = "window")]
fn read_ready_with_timeout(read_fd: i32, timeout_ms: i32) -> Result<String, String> {
    // SAFETY: `read_fd` appartient exclusivement à cette fonction et sera fermé à la sortie.
    let file = unsafe { fs::File::from_raw_fd(read_fd) };
    let mut pfd = libc::pollfd {
        fd: read_fd,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc > 0 {
            let mut line = String::new();
            let mut reader = BufReader::new(file);
            let _ = reader.read_line(&mut line);
            return Ok(line);
        }
        if rc == 0 {
            return Err("délai dépassé à l'ouverture de la fenêtre".into());
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err.to_string());
    }
}

/// Demande proprement au shell parent de se fermer (libère le terminal qui vient de lancer Sidetty).
#[cfg(feature = "window")]
pub fn close_calling_shell(ppid: i32) {
    if ppid > 1 {
        unsafe {
            libc::kill(ppid, libc::SIGHUP);
        }
    }
}

/// Génère un petit wrapper shell optionnel (`eval "$(sidetty-tui shell-init bash)"`) pour ceux
/// qui préfèrent un `exit` au niveau du shell plutôt qu'un signal `SIGHUP`.
pub fn shell_init_snippet(shell: &str) -> String {
    match shell.trim().to_ascii_lowercase().as_str() {
        "fish" => concat!(
            "function sidetty-tui --wraps sidetty-tui --description 'Lance sidetty-tui en fenêtre borderless et ferme le terminal'\n",
            "    command sidetty-tui --window --keep-terminal $argv; and exit\n",
            "end\n",
        )
        .into(),
        _ => concat!(
            "sidetty-tui() {\n",
            "    command sidetty-tui --window --keep-terminal \"$@\" && exit\n",
            "}\n",
        )
        .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_supports_modes_and_dirs() {
        let args: Vec<String> = vec!["--window", "--keep-terminal", "/tmp/a", "/tmp/b"]
            .into_iter()
            .map(String::from)
            .collect();
        let opts = parse_args(&args).unwrap();
        assert_eq!(opts.mode, RunMode::Window);
        assert_eq!(opts.close_terminal, TerminalClosePolicy::Never);
        assert_eq!(opts.dirs, vec![PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b")]);
    }

    #[test]
    fn parse_args_tty_and_shell_init() {
        let tty: Vec<String> = vec!["--tty", "."].into_iter().map(String::from).collect();
        let opts = parse_args(&tty).unwrap();
        assert_eq!(opts.mode, RunMode::Tty);
        assert_eq!(opts.dirs, vec![PathBuf::from(".")]);

        let init: Vec<String> = vec!["shell-init", "fish"].into_iter().map(String::from).collect();
        let opts = parse_args(&init).unwrap();
        assert_eq!(opts.shell_init.as_deref(), Some("fish"));
    }

    #[test]
    fn parse_args_rejects_unknown_flag() {
        let args = vec!["--nope".to_string()];
        assert!(parse_args(&args).is_err());
    }
}
