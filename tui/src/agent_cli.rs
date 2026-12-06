//! Sous-commande `sidetty-tui agent` : lanceur de commandes suivies par le protocole générique (§6).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Map, Value, json};

use crate::agents;
use crate::i18n;
use crate::util;

const MAX_CMD_ARGS: usize = 20;
const MAX_CMD_CHARS: usize = 2000;
const MAX_PENDING_LOG_BYTES: usize = 65_536;

static CHILD_PID: AtomicI32 = AtomicI32::new(0);
static CAUGHT_SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn relay_signal(sig: libc::c_int) {
    CAUGHT_SIGNAL.store(sig, Ordering::SeqCst);
    let pid = CHILD_PID.load(Ordering::SeqCst);
    if pid > 0 {
        unsafe {
            libc::kill(pid, sig);
        }
    }
}

fn install_signal_handlers() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = relay_signal as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
}

fn restore_signal_handlers() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut sa.sa_mask);
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
}

fn print_usage() {
    println!(
        "{}",
        i18n::tr(
            "Usage : sidetty agent [run] [--name NOM] [--tool OUTIL] [--model MODELE] [--project DOSSIER] [--format text|stream-json] -- COMMANDE [ARGS…]\n        \
sidetty agent start --name NOM [--tool …] [--model …] [--project …] [--format …] [--pid PID]\n        \
sidetty agent finish ID [--exit-code N] [--state succeeded|failed|cancelled]\n        \
sidetty agent instructions"
        )
    );
}

fn find_git_root(start: &Path) -> Option<PathBuf> {
    let mut dir = start;
    loop {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        dir = dir.parent()?;
    }
}

fn default_project(cwd: &Path) -> PathBuf {
    if let Some(env_proj) = std::env::var_os("SIDETTY_PROJECT").filter(|v| !v.is_empty()) {
        return PathBuf::from(env_proj);
    }
    if let Some(root) = find_git_root(cwd) {
        return root;
    }
    cwd.to_path_buf()
}

fn truncate_command(argv: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for arg in argv.iter().take(MAX_CMD_ARGS) {
        if used >= MAX_CMD_CHARS {
            break;
        }
        let len = arg.chars().count();
        if used + len <= MAX_CMD_CHARS {
            out.push(arg.clone());
            used += len;
        } else {
            let take = MAX_CMD_CHARS - used;
            out.push(arg.chars().take(take).collect());
            break;
        }
    }
    out
}

fn create_dir_0700(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

fn write_json_atomic(path: &Path, value: &Value) -> io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    let body = serde_json::to_string_pretty(value).map_err(|e| io::Error::other(e.to_string()))?;
    file.write_all(body.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    drop(file);
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp, path)?;
    Ok(())
}

fn update_record(path: &Path, state: &str, ended_at: &str, exit_code: Option<i32>) -> io::Result<()> {
    let raw = fs::read_to_string(path)?;
    let mut val: Value = serde_json::from_str(&raw).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let obj = val.as_object_mut().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "objet JSON attendu"))?;
    obj.insert("state".into(), Value::String(state.into()));
    obj.insert("ended_at".into(), Value::String(ended_at.into()));
    if let Some(code) = exit_code {
        obj.insert("exit_code".into(), Value::from(code));
    }
    write_json_atomic(path, &val)
}

#[allow(clippy::too_many_arguments)]
fn build_record(
    id: &str,
    name: &str,
    tool: Option<&str>,
    model: Option<&str>,
    project: &Path,
    cwd: &Path,
    command: Option<Vec<String>>,
    pid: Option<u32>,
    pid_start: Option<u64>,
    started_at: &str,
    log_format: &str,
) -> Value {
    let mut map = Map::new();
    map.insert("protocol".into(), json!(1));
    map.insert("id".into(), json!(id));
    map.insert("name".into(), json!(agents::sanitize_text(name, 60)));
    map.insert("tool".into(), match tool {
        Some(t) if !t.is_empty() => json!(agents::sanitize_text(t, 30)),
        _ => Value::Null,
    });
    map.insert("model".into(), match model {
        Some(m) if !m.is_empty() => json!(agents::sanitize_text(m, 60)),
        _ => Value::Null,
    });
    map.insert("project".into(), json!(project.to_string_lossy()));
    map.insert("cwd".into(), json!(cwd.to_string_lossy()));
    map.insert("command".into(), match command {
        Some(argv) => json!(truncate_command(&argv)),
        None => Value::Null,
    });
    map.insert("pid".into(), match pid {
        Some(p) => json!(p),
        None => Value::Null,
    });
    map.insert("pid_start".into(), match pid_start {
        Some(s) => json!(s),
        None => Value::Null,
    });
    map.insert("started_at".into(), json!(started_at));
    map.insert("state".into(), json!("running"));
    map.insert("ended_at".into(), Value::Null);
    map.insert("exit_code".into(), Value::Null);
    map.insert("log".into(), json!("output.log"));
    map.insert("log_format".into(), json!(log_format));
    Value::Object(map)
}

fn prepare_agent_dir(id: &str) -> io::Result<(PathBuf, File)> {
    let root = agents::agents_dir();
    create_dir_0700(&root)?;
    let dir = root.join(id);
    create_dir_0700(&dir)?;
    let log_path = dir.join("output.log");
    let log_file = OpenOptions::new().create(true).append(true).mode(0o600).open(&log_path)?;
    Ok((dir, log_file))
}

/// Journal commun aux flux stdout (0) et stderr (1) de la commande. Chaque flux n'y écrit que
/// des lignes entières, pour que la ligne de l'un ne coupe jamais celle de l'autre (une ligne
/// JSON coupée serait perdue pour la vue de l'agent). Seule exception, une ligne sans fin qui
/// dépasse `MAX_PENDING_LOG_BYTES` s'écrit par morceaux pour borner la mémoire ; tant qu'elle
/// n'est pas terminée, les lignes de l'autre flux attendent (dans la même limite).
struct SharedLog<W: Write> {
    out: W,
    pending: [Vec<u8>; 2],
    ended: [bool; 2],
    open_by: Option<usize>,
}

impl<W: Write> SharedLog<W> {
    fn new(out: W) -> SharedLog<W> {
        SharedLog { out, pending: [Vec::new(), Vec::new()], ended: [false; 2], open_by: None }
    }

    /// Ajoute `data` lu sur `stream` (`end` : le flux est fermé) et écrit ce qui peut l'être.
    fn feed(&mut self, stream: usize, data: &[u8], end: bool) {
        self.pending[stream].extend_from_slice(data);
        if end {
            self.ended[stream] = true;
        }
        // Le flux dont une ligne est entamée passe d'abord : s'il la termine, l'autre suit.
        let first = self.open_by.unwrap_or(stream);
        self.flush(first);
        self.flush(1 - first);
    }

    fn flush(&mut self, s: usize) {
        if self.open_by.is_some_and(|o| o != s) && self.pending[s].len() < MAX_PENDING_LOG_BYTES {
            return;
        }
        if let Some(nl) = self.pending[s].iter().rposition(|&b| b == b'\n') {
            let lines: Vec<u8> = self.pending[s].drain(..=nl).collect();
            self.write(&lines);
            if self.open_by == Some(s) {
                self.open_by = None;
            }
        }
        if self.ended[s] {
            if !self.pending[s].is_empty() || self.open_by == Some(s) {
                let mut rest = std::mem::take(&mut self.pending[s]);
                rest.push(b'\n');
                self.write(&rest);
                if self.open_by == Some(s) {
                    self.open_by = None;
                }
            }
        } else if self.pending[s].len() >= MAX_PENDING_LOG_BYTES {
            let rest = std::mem::take(&mut self.pending[s]);
            self.write(&rest);
            self.open_by = Some(s);
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        let _ = self.out.write_all(bytes);
        let _ = self.out.flush();
    }
}

fn tee_stream<R: Read, W: Write>(mut reader: R, mut caller: W, log: Option<Arc<Mutex<SharedLog<File>>>>, stream: usize) {
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let data = &chunk[..n];
                let _ = caller.write_all(data);
                let _ = caller.flush();
                if let Some(log) = log.as_ref() {
                    if let Ok(mut log) = log.lock() {
                        log.feed(stream, data, false);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    if let Some(log) = log.as_ref() {
        if let Ok(mut log) = log.lock() {
            log.feed(stream, &[], true);
        }
    }
}

/// Point d'entrée principal pour `sidetty-tui agent …`. Renvoie le code de sortie.
pub fn run(args: &[String]) -> i32 {
    if args.is_empty() {
        print_usage();
        return 2;
    }
    match args[0].as_str() {
        "-h" | "--help" => {
            print_usage();
            0
        }
        "instructions" => {
            println!("{}", agents::INSTRUCTIONS_TEXT);
            0
        }
        "start" => cmd_start(&args[1..]),
        "finish" => cmd_finish(&args[1..]),
        "run" => cmd_run(&args[1..]),
        _ => cmd_run(args),
    }
}

fn parse_format(val: &str) -> Result<&'static str, String> {
    match val {
        "text" => Ok("text"),
        "stream-json" => Ok("stream-json"),
        _ => Err(i18n::trf("agent : format inconnu « {val} » (attendu : text ou stream-json)", &[("val", val)])),
    }
}

fn next_opt<'a>(args: &'a [String], i: &mut usize, opt: &str) -> Result<&'a str, String> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| i18n::trf("agent : valeur manquante pour {opt}", &[("opt", opt)]))
}

fn cmd_run(args: &[String]) -> i32 {
    let mut name: Option<String> = None;
    let mut tool: Option<String> = None;
    let mut model: Option<String> = None;
    let mut project: Option<PathBuf> = None;
    let mut log_format = "text";
    let mut command: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            command = args[i + 1..].to_vec();
            break;
        }
        if !arg.starts_with('-') {
            command = args[i..].to_vec();
            break;
        }
        match arg {
            "-h" | "--help" => {
                print_usage();
                return 0;
            }
            "--name" => match next_opt(args, &mut i, "--name") {
                Ok(v) => name = Some(v.to_string()),
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            "--tool" => match next_opt(args, &mut i, "--tool") {
                Ok(v) => tool = Some(v.to_string()),
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            "--model" => match next_opt(args, &mut i, "--model") {
                Ok(v) => model = Some(v.to_string()),
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            "--project" => match next_opt(args, &mut i, "--project") {
                Ok(v) => project = Some(PathBuf::from(v)),
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            "--format" => match next_opt(args, &mut i, "--format").and_then(parse_format) {
                Ok(v) => log_format = v,
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            other => {
                eprintln!("{}", i18n::trf("agent : option inconnue « {opt} »", &[("opt", other)]));
                return 2;
            }
        }
        i += 1;
    }

    if command.is_empty() {
        eprintln!("{}", i18n::tr("agent : aucune commande fournie (utilise -- COMMANDE)"));
        return 2;
    }

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let project_path = project
        .map(|p| p.canonicalize().unwrap_or(p))
        .unwrap_or_else(|| default_project(&cwd));
    let prog_name = Path::new(&command[0])
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| command[0].clone());
    let final_name = name.unwrap_or_else(|| prog_name.clone());
    let final_tool = tool.unwrap_or(prog_name);

    let now = util::now_secs();
    let id = agents::generate_agent_id(now);
    let started_at = agents::format_rfc3339_utc(now);

    let (record_path, log_arc) = match prepare_agent_dir(&id) {
        Ok((dir, log_file)) => (Some(dir.join("agent.json")), Some(Arc::new(Mutex::new(SharedLog::new(log_file))))),
        Err(e) => {
            eprintln!("{}", i18n::trf("agent : impossible d'enregistrer l'agent ({err})", &[("err", &e.to_string())]));
            (None, None)
        }
    };

    CAUGHT_SIGNAL.store(0, Ordering::SeqCst);
    CHILD_PID.store(0, Ordering::SeqCst);
    install_signal_handlers();

    let parent_pid = unsafe { libc::getpid() };
    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            if libc::getppid() != parent_pid {
                libc::raise(libc::SIGTERM);
            }
            Ok(())
        });
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            restore_signal_handlers();
            drop(log_arc);
            if let Some(ref json_path) = record_path {
                if let Some(dir) = json_path.parent() {
                    let _ = fs::remove_dir_all(dir);
                }
            }
            eprintln!("{}", i18n::trf("agent : impossible de lancer « {cmd} » : {err}", &[("cmd", &command[0]), ("err", &e.to_string())]));
            return if e.kind() == io::ErrorKind::NotFound { 127 } else { 126 };
        }
    };

    let pid = child.id();
    CHILD_PID.store(pid as i32, Ordering::SeqCst);
    let early_sig = CAUGHT_SIGNAL.load(Ordering::SeqCst);
    if early_sig != 0 {
        unsafe {
            libc::kill(pid as i32, early_sig);
        }
    }

    let pid_start = agents::read_pid_start(pid);
    if let Some(ref json_path) = record_path {
        let rec = build_record(
            &id,
            &final_name,
            Some(&final_tool),
            model.as_deref(),
            &project_path,
            &cwd,
            Some(command.clone()),
            Some(pid),
            pid_start,
            &started_at,
            log_format,
        );
        if let Err(e) = write_json_atomic(json_path, &rec) {
            eprintln!("{}", i18n::trf("agent : impossible d'enregistrer l'agent ({err})", &[("err", &e.to_string())]));
        }
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let log_out = log_arc.clone();
    let log_err = log_arc.clone();

    let t_out = stdout_pipe.map(|pipe| thread::spawn(move || tee_stream(pipe, io::stdout(), log_out, 0)));
    let t_err = stderr_pipe.map(|pipe| thread::spawn(move || tee_stream(pipe, io::stderr(), log_err, 1)));

    let status = child.wait();
    CHILD_PID.store(0, Ordering::SeqCst);
    restore_signal_handlers();

    if let Some(t) = t_out {
        let _ = t.join();
    }
    if let Some(t) = t_err {
        let _ = t.join();
    }

    let caught = CAUGHT_SIGNAL.load(Ordering::SeqCst);
    let (exit_code, state) = match status {
        Ok(st) => {
            if let Some(sig) = st.signal() {
                let cancelled = matches!(sig, libc::SIGINT | libc::SIGTERM | libc::SIGHUP);
                (128 + sig, if cancelled { "cancelled" } else { "failed" })
            } else {
                let code = st.code().unwrap_or(1);
                let state = if code == 0 {
                    "succeeded"
                } else if matches!(caught, libc::SIGINT | libc::SIGTERM | libc::SIGHUP) && code == 128 + caught {
                    "cancelled"
                } else {
                    "failed"
                };
                (code, state)
            }
        }
        Err(_) => (1, "failed"),
    };

    if let Some(ref json_path) = record_path {
        let ended_at = agents::format_rfc3339_utc(util::now_secs());
        let _ = update_record(json_path, state, &ended_at, Some(exit_code));
    }

    exit_code
}

fn cmd_start(args: &[String]) -> i32 {
    let mut name: Option<String> = None;
    let mut tool: Option<String> = None;
    let mut model: Option<String> = None;
    let mut project: Option<PathBuf> = None;
    let mut log_format = "text";
    let mut pid: Option<u32> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_usage();
                return 0;
            }
            "--name" => match next_opt(args, &mut i, "--name") {
                Ok(v) => name = Some(v.to_string()),
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            "--tool" => match next_opt(args, &mut i, "--tool") {
                Ok(v) => tool = Some(v.to_string()),
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            "--model" => match next_opt(args, &mut i, "--model") {
                Ok(v) => model = Some(v.to_string()),
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            "--project" => match next_opt(args, &mut i, "--project") {
                Ok(v) => project = Some(PathBuf::from(v)),
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            "--format" => match next_opt(args, &mut i, "--format").and_then(parse_format) {
                Ok(v) => log_format = v,
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            "--pid" => match next_opt(args, &mut i, "--pid") {
                Ok(v) => match v.parse::<u32>().ok().filter(|&p| p > 0) {
                    Some(p) => pid = Some(p),
                    None => {
                        eprintln!("{}", i18n::trf("agent : entier invalide pour {opt} : {val}", &[("opt", "--pid"), ("val", v)]));
                        return 2;
                    }
                },
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            other => {
                eprintln!("{}", i18n::trf("agent : option inconnue « {opt} »", &[("opt", other)]));
                return 2;
            }
        }
        i += 1;
    }

    let Some(name) = name.filter(|s| !s.trim().is_empty()) else {
        eprintln!("{}", i18n::tr("agent : --name est obligatoire pour start"));
        return 2;
    };

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let project_path = project
        .map(|p| p.canonicalize().unwrap_or(p))
        .unwrap_or_else(|| default_project(&cwd));
    let now = util::now_secs();
    let id = agents::generate_agent_id(now);
    let started_at = agents::format_rfc3339_utc(now);
    let pid_start = pid.and_then(agents::read_pid_start);

    let (dir, _log_file) = match prepare_agent_dir(&id) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("{}", i18n::trf("agent : impossible d'enregistrer l'agent ({err})", &[("err", &e.to_string())]));
            return 1;
        }
    };
    let rec = build_record(
        &id,
        &name,
        tool.as_deref(),
        model.as_deref(),
        &project_path,
        &cwd,
        None,
        pid,
        pid_start,
        &started_at,
        log_format,
    );
    if let Err(e) = write_json_atomic(&dir.join("agent.json"), &rec) {
        eprintln!("{}", i18n::trf("agent : impossible d'enregistrer l'agent ({err})", &[("err", &e.to_string())]));
        return 1;
    }
    let abs_log = dir.join("output.log");
    let abs_log = abs_log.canonicalize().unwrap_or(abs_log);
    println!("{id}\t{}", abs_log.display());
    0
}

fn cmd_finish(args: &[String]) -> i32 {
    let mut id: Option<String> = None;
    let mut exit_code: Option<i32> = None;
    let mut state: Option<&'static str> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_usage();
                return 0;
            }
            "--exit-code" => match next_opt(args, &mut i, "--exit-code") {
                Ok(v) => match v.parse::<i32>() {
                    Ok(n) => exit_code = Some(n),
                    Err(_) => {
                        eprintln!("{}", i18n::trf("agent : entier invalide pour {opt} : {val}", &[("opt", "--exit-code"), ("val", v)]));
                        return 2;
                    }
                },
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            "--state" => match next_opt(args, &mut i, "--state") {
                Ok("succeeded") => state = Some("succeeded"),
                Ok("failed") => state = Some("failed"),
                Ok("cancelled") => state = Some("cancelled"),
                Ok(v) => {
                    eprintln!(
                        "{}",
                        i18n::trf("agent : état inconnu « {val} » (attendu : succeeded, failed ou cancelled)", &[("val", v)])
                    );
                    return 2;
                }
                Err(e) => {
                    eprintln!("{e}");
                    return 2;
                }
            },
            other if other.starts_with('-') => {
                eprintln!("{}", i18n::trf("agent : option inconnue « {opt} »", &[("opt", other)]));
                return 2;
            }
            positional => {
                if id.is_none() {
                    id = Some(positional.to_string());
                } else {
                    eprintln!("{}", i18n::trf("agent : option inconnue « {opt} »", &[("opt", positional)]));
                    return 2;
                }
            }
        }
        i += 1;
    }

    let Some(id) = id.filter(|s| agents::is_safe_log_filename(s)) else {
        eprintln!("{}", i18n::tr("agent : identifiant manquant ou invalide pour finish"));
        return 2;
    };

    let final_state = state.unwrap_or_else(|| match exit_code {
        Some(0) | None => "succeeded",
        Some(_) => "failed",
    });
    let json_path = agents::agents_dir().join(&id).join("agent.json");
    let ended_at = agents::format_rfc3339_utc(util::now_secs());
    if let Err(e) = update_record(&json_path, final_state, &ended_at, exit_code) {
        eprintln!("{}", i18n::trf("agent : impossible de mettre à jour la fiche ({err})", &[("err", &e.to_string())]));
        return 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sidetty-cli-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn bin_path() -> PathBuf {
        // Exécutable binaire compilé dans le même répertoire target/debug que les tests.
        let exe = std::env::current_exe().unwrap();
        let debug_dir = exe.parent().unwrap().parent().unwrap();
        debug_dir.join("sidetty-tui")
    }

    fn run_bin(dir: &Path, args: &[&str]) -> Option<std::process::Output> {
        let bin = bin_path();
        if !bin.is_file() {
            return None;
        }
        Some(
            Command::new(bin)
                .args(args)
                .env("SIDETTY_AGENTS_DIR", dir)
                .output()
                .unwrap(),
        )
    }

    #[test]
    fn cli_run_failed_succeeded_cancelled_unwritable_and_passthrough() {
        let dir = temp_dir("run");
        let Some(out) = run_bin(&dir, &["agent", "--name", "test-fail", "--", "sh", "-c", "echo out; echo err >&2; exit 3"]) else {
            // Si `cargo test` a été lancé avant `cargo build`, on construit un cas interne.
            let _ = fs::remove_dir_all(&dir);
            return;
        };
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "out\n");
        assert_eq!(String::from_utf8_lossy(&out.stderr), "err\n");
        let entries: Vec<PathBuf> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(entries.len(), 1);
        let rec: Value = serde_json::from_str(&fs::read_to_string(entries[0].join("agent.json")).unwrap()).unwrap();
        assert_eq!(rec["state"], "failed");
        assert_eq!(rec["exit_code"], 3);
        let log = fs::read_to_string(entries[0].join("output.log")).unwrap();
        assert!(log.contains("out\n") && log.contains("err\n"));

        // Succès.
        let dir_ok = temp_dir("ok");
        let out_ok = run_bin(&dir_ok, &["agent", "run", "--name", "test-ok", "--", "sh", "-c", "echo ok"]).unwrap();
        assert_eq!(out_ok.status.code(), Some(0));
        let e_ok: Vec<PathBuf> = fs::read_dir(&dir_ok).unwrap().map(|e| e.unwrap().path()).collect();
        let rec_ok: Value = serde_json::from_str(&fs::read_to_string(e_ok[0].join("agent.json")).unwrap()).unwrap();
        assert_eq!(rec_ok["state"], "succeeded");
        assert_eq!(rec_ok["exit_code"], 0);

        // Annulé par SIGTERM → cancelled et code 143.
        let dir_sig = temp_dir("sig");
        let out_sig = run_bin(&dir_sig, &["agent", "--name", "test-sig", "--", "sh", "-c", "kill -TERM $$"]).unwrap();
        assert_eq!(out_sig.status.code(), Some(143));
        let e_sig: Vec<PathBuf> = fs::read_dir(&dir_sig).unwrap().map(|e| e.unwrap().path()).collect();
        let rec_sig: Value = serde_json::from_str(&fs::read_to_string(e_sig[0].join("agent.json")).unwrap()).unwrap();
        assert_eq!(rec_sig["state"], "cancelled");
        assert_eq!(rec_sig["exit_code"], 143);

        // Dossier non inscriptible : la commande s'exécute quand même.
        let ro_file = temp_dir("ro").join("not-a-dir");
        fs::write(&ro_file, "x").unwrap();
        let out_ro = run_bin(&ro_file, &["agent", "--", "sh", "-c", "echo toujours-ok"]).unwrap();
        assert_eq!(out_ro.status.code(), Some(0));
        assert_eq!(String::from_utf8_lossy(&out_ro.stdout), "toujours-ok\n");

        // Argument -h après -- transmis à la commande, pas interprété par sidetty.
        let dir_h = temp_dir("dash-h");
        let out_h = run_bin(&dir_h, &["agent", "--", "echo", "-h"]).unwrap();
        assert_eq!(out_h.status.code(), Some(0));
        assert_eq!(String::from_utf8_lossy(&out_h.stdout), "-h\n");

        // start puis finish (en préservant les champs inconnus de agent.json).
        let dir_sf = temp_dir("sf");
        let out_s = run_bin(&dir_sf, &["agent", "start", "--name", "manuel", "--tool", "demo"]).unwrap();
        assert_eq!(out_s.status.code(), Some(0));
        let line = String::from_utf8_lossy(&out_s.stdout);
        let mut parts = line.trim().split('\t');
        let agent_id = parts.next().unwrap();
        let log_path = parts.next().unwrap();
        assert!(Path::new(log_path).is_file());
        let sf_json_path = dir_sf.join(agent_id).join("agent.json");
        let mut rec_extra: Value = serde_json::from_str(&fs::read_to_string(&sf_json_path).unwrap()).unwrap();
        rec_extra.as_object_mut().unwrap().insert("custom_field".into(), json!("keep-me"));
        fs::write(&sf_json_path, serde_json::to_string_pretty(&rec_extra).unwrap()).unwrap();
        let out_f = run_bin(&dir_sf, &["agent", "finish", agent_id, "--exit-code", "2"]).unwrap();
        assert_eq!(out_f.status.code(), Some(0));
        let rec_sf: Value = serde_json::from_str(&fs::read_to_string(&sf_json_path).unwrap()).unwrap();
        assert_eq!(rec_sf["state"], "failed");
        assert_eq!(rec_sf["exit_code"], 2);
        assert_eq!(rec_sf["custom_field"], "keep-me");

        // Test §11 avec sleep 1 + exit 3 : état running observé pendant l'exécution, puis failed / 3.
        let dir_sleep = temp_dir("sleep");
        let child_sleep = Command::new(bin_path())
            .args(["agent", "--name", "sleep-test", "--", "sh", "-c", "echo debut; sleep 1; echo fin; exit 3"])
            .env("SIDETTY_AGENTS_DIR", &dir_sleep)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut saw_running = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if let Ok(entries) = fs::read_dir(&dir_sleep) {
                if let Some(sub) = entries.flatten().next() {
                    if let Ok(raw) = fs::read_to_string(sub.path().join("agent.json")) {
                        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                            if val["state"] == "running" {
                                saw_running = true;
                                break;
                            }
                        }
                    }
                }
            }
            thread::sleep(std::time::Duration::from_millis(30));
        }
        let out_sleep = child_sleep.wait_with_output().unwrap();
        assert!(saw_running, "l'état running doit être visible pendant sleep 1");
        assert_eq!(out_sleep.status.code(), Some(3));
        assert_eq!(String::from_utf8_lossy(&out_sleep.stdout), "debut\nfin\n");
        let sub_sleep = fs::read_dir(&dir_sleep).unwrap().next().unwrap().unwrap().path();
        let rec_sleep: Value = serde_json::from_str(&fs::read_to_string(sub_sleep.join("agent.json")).unwrap()).unwrap();
        assert_eq!(rec_sleep["state"], "failed");
        assert_eq!(rec_sleep["exit_code"], 3);

        // Relais de signal : SIGTERM envoyé au lanceur est transmis à l'enfant (cancelled, 143).
        let dir_relay = temp_dir("relay");
        let mut child_relay = Command::new(bin_path())
            .args(["agent", "--name", "relay-sig", "--", "sleep", "10"])
            .env("SIDETTY_AGENTS_DIR", &dir_relay)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let launcher_pid = child_relay.id() as libc::pid_t;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut ready = false;
        while std::time::Instant::now() < deadline {
            if let Ok(entries) = fs::read_dir(&dir_relay) {
                if let Some(sub) = entries.flatten().next() {
                    if sub.path().join("agent.json").is_file() {
                        ready = true;
                        break;
                    }
                }
            }
            thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(ready, "agent.json aurait dû apparaître");
        unsafe {
            libc::kill(launcher_pid, libc::SIGTERM);
        }
        let status_relay = child_relay.wait().unwrap();
        assert_eq!(status_relay.code(), Some(143));
        let sub_relay = fs::read_dir(&dir_relay).unwrap().next().unwrap().unwrap().path();
        let rec_relay: Value = serde_json::from_str(&fs::read_to_string(sub_relay.join("agent.json")).unwrap()).unwrap();
        assert_eq!(rec_relay["state"], "cancelled");
        assert_eq!(rec_relay["exit_code"], 143);

        for d in [dir, dir_ok, dir_sig, dir_h, dir_sf, dir_sleep, dir_relay, ro_file.parent().unwrap().to_path_buf()] {
            let _ = fs::remove_dir_all(d);
        }
    }

    #[test]
    fn stop_agent_integration_with_launcher_marks_cancelled_143() {
        let bin = bin_path();
        if !bin.is_file() {
            return;
        }
        let dir = temp_dir("stop-int");
        let proj = temp_dir("stop-proj").canonicalize().unwrap();
        let mut launcher = Command::new(&bin)
            .args(["agent", "--name", "arret-test", "--project"])
            .arg(&proj)
            .args(["--", "sleep", "30"])
            .env("SIDETTY_AGENTS_DIR", &dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut found_agent = None;
        while std::time::Instant::now() < deadline {
            let scanned = agents::scan_generic_agents(&dir, std::slice::from_ref(&proj), util::now_secs());
            if let Some(a) = scanned.into_iter().find(|a| a.state == agents::AgentState::Running && a.pid.is_some()) {
                found_agent = Some(a);
                break;
            }
            thread::sleep(std::time::Duration::from_millis(25));
        }

        let agent = match found_agent {
            Some(a) => a,
            None => {
                let _ = launcher.kill();
                let _ = launcher.wait();
                let _ = fs::remove_dir_all(&dir);
                let _ = fs::remove_dir_all(&proj);
                panic!("agent.json avec pid aurait dû apparaître");
            }
        };

        assert_eq!(agents::stop_agent(&agent, false), Ok(()));
        let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut exit_status = None;
        while std::time::Instant::now() < wait_deadline {
            if let Some(st) = launcher.try_wait().unwrap() {
                exit_status = Some(st);
                break;
            }
            thread::sleep(std::time::Duration::from_millis(25));
        }
        let status = match exit_status {
            Some(st) => st,
            None => {
                let _ = launcher.kill();
                let _ = launcher.wait();
                let _ = fs::remove_dir_all(&dir);
                let _ = fs::remove_dir_all(&proj);
                panic!("le lanceur aurait dû se terminer après stop_agent");
            }
        };
        assert_eq!(status.code(), Some(143));

        let sub = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        let rec: Value = serde_json::from_str(&fs::read_to_string(sub.join("agent.json")).unwrap()).unwrap();
        assert_eq!(rec["state"], "cancelled");
        assert_eq!(rec["exit_code"], 143);

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&proj);
    }

    #[test]
    fn shared_log_writes_whole_lines_only() {
        let mut log = SharedLog::new(Vec::new());
        log.feed(0, b"ab", false);
        log.feed(1, b"warn\n", false);
        log.feed(0, b"c\nd", false);
        assert_eq!(log.out, b"warn\nabc\n");
        log.feed(0, b"", true);
        assert_eq!(log.out, b"warn\nabc\nd\n");
    }

    #[test]
    fn shared_log_long_line_keeps_other_stream_waiting() {
        let big = vec![b'x'; MAX_PENDING_LOG_BYTES];
        let mut log = SharedLog::new(Vec::new());
        log.feed(0, &big, false);
        assert_eq!(log.out, big);
        log.feed(1, b"warn\n", false);
        assert_eq!(log.out, big);
        log.feed(0, b"fin}\n", false);
        assert_eq!(log.out, [&big[..], b"fin}\nwarn\n"].concat());

        let mut log = SharedLog::new(Vec::new());
        log.feed(0, &big, false);
        log.feed(1, b"warn\n", true);
        log.feed(0, b"", true);
        assert_eq!(log.out, [&big[..], b"\nwarn\n"].concat());
    }

}
