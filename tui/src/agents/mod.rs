//! Découverte des agents (sous-agents Claude Code et protocole générique sidetty),
//! états, nettoyage, rendu des journaux en lignes neutres et instructions pour les IA.

pub mod cli;

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::i18n;
use crate::util;

pub const STALE_SECS: i64 = 15 * 60;
pub const RECENT_FINISHED_SECS: i64 = 10 * 60;
pub const GRACE_SECS: i64 = 30;
pub const MAX_PANEL_ROWS: usize = 5;
pub const HISTORY_LIMIT: usize = 20;
pub const SESSION_MAX_AGE_SECS: i64 = 24 * 3600;
pub const MAX_INITIAL_LOG_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_DETECT_BYTES: u64 = 1024 * 1024;
/// Lignes non vides examinées pour trouver le début d'un flux : une CLI peut écrire des
/// avertissements (stderr) avant son premier événement JSON.
pub const MAX_DETECT_LINES: usize = 50;
pub const MAX_LINE_CHARS: usize = 4000;
pub const MAX_TOOL_RESULT_LINES: usize = 12;
pub const MAX_TOOL_SUMMARY_CHARS: usize = 200;
pub const MAX_TASK_ITEMS: usize = 30;
pub const PROMPT_COLLAPSE_LINES: usize = 8;
pub const MAX_ENTRIES: usize = 5_000;
pub const PRUNE_ENTRIES_TO: usize = 4_000;
pub const AGY_TRANSCRIPT_WAIT: Duration = Duration::from_secs(10);
pub const FORCE_STOP_DELAY: Duration = Duration::from_secs(5);

pub const INSTRUCTIONS_START: &str = "<!-- sidetty:agents:start -->";
pub const INSTRUCTIONS_END: &str = "<!-- sidetty:agents:end -->";

/// Texte destiné aux IA (en anglais dans les deux langues, entouré de marqueurs).
pub const INSTRUCTIONS_TEXT: &str = "\
<!-- sidetty:agents:start -->
## Agents visible in sidetty

When the environment variable `SIDETTY_AGENT_CMD` is set, you are running inside sidetty.
Launch every long-running or background agent (another AI CLI in print mode, a sub-agent
script, a long autonomous task) through it, so the user can watch it work:

    $SIDETTY_AGENT_CMD --name \"<what it does, max 40 chars>\" -- <command> <args…>

The user reads the agent's output live in a tab. sidetty turns these event streams into a
readable conversation, so always launch these CLIs with exactly these output options:

    claude -p \"<task>\" --output-format stream-json --verbose
    codex exec --json \"<task>\"
    agy --print \"<task>\" --output-format stream-json

Other formats leave the tab empty until the end, or fill it with raw JSON. Any other program
should print plain text as it works. Launch one agent per call, directly: a script that runs
several agents, or filters or hides their output, breaks the display. If the stream is too
long for you, redirect the launcher's own output (`… -- agy … > run.jsonl 2>&1`) and read the
end of the file: the tab still shows everything.

Output still reaches you as usual and the exit code is preserved. Do not use it for short
commands (builds, tests, git). Claude Code sub-agents are detected automatically: no wrapper
needed for them.
<!-- sidetty:agents:end -->";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentSource {
    ClaudeCode,
    Generic,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentState {
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
    Stale,
}

impl AgentState {
    pub fn is_active(self) -> bool {
        self == AgentState::Running
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogFormat {
    ClaudeJsonl,
    Text,
    StreamJson,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub key: String,
    pub id: String,
    pub source: AgentSource,
    pub name: String,
    pub tool: String,
    pub agent_type: Option<String>,
    pub model: Option<String>,
    pub project: PathBuf,
    pub cwd: Option<PathBuf>,
    pub command: Vec<String>,
    pub state: AgentState,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub last_activity: i64,
    pub exit_code: Option<i32>,
    pub log_path: PathBuf,
    pub log_format: LogFormat,
    pub pid: Option<u32>,
    pub pid_start: Option<u64>,
}

impl Agent {
    /// Durée à afficher (en secondes) : depuis le début jusqu'à maintenant ou la fin.
    pub fn duration_secs(&self, now: i64) -> i64 {
        let end = match self.state {
            AgentState::Running | AgentState::Stale => now,
            _ => self.ended_at.unwrap_or(self.last_activity),
        };
        (end - self.started_at).max(0)
    }

    /// Date de fin effective (pour la fenêtre des 10 dernières minutes).
    pub fn finished_at(&self) -> i64 {
        self.ended_at.unwrap_or(self.last_activity)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntryKind {
    Prompt,
    Thinking,
    Text,
    Tool,
    Result,
    Error,
    Plain,
    End,
}

impl EntryKind {
    /// Vrai si l'entrée est un repère de navigation (`n` / `N`) : consigne, réponse ou erreur.
    pub fn is_landmark(self) -> bool {
        matches!(self, EntryKind::Prompt | EntryKind::Text | EntryKind::Error)
    }

    #[cfg(test)]
    pub fn tag(self) -> &'static str {
        match self {
            EntryKind::Prompt => "prompt",
            EntryKind::Thinking => "thinking",
            EntryKind::Text => "text",
            EntryKind::Tool => "tool",
            EntryKind::Result => "result",
            EntryKind::Error => "error",
            EntryKind::Plain => "plain",
            EntryKind::End => "end",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub kind: EntryKind,
    pub text: String,
}

/// Résultat d'une lecture incrémentale du journal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadChunk {
    pub reset: bool,
    pub entries: Vec<LogEntry>,
}

/// Élagage avec hystérésis : au-delà de 5 000 entrées, on revient à 4 000.
/// Renvoie le nombre d'entrées retirées.
pub fn prune_entries(entries: &mut Vec<LogEntry>) -> usize {
    if entries.len() > MAX_ENTRIES {
        let excess = entries.len() - PRUNE_ENTRIES_TO;
        entries.drain(..excess);
        excess
    } else {
        0
    }
}

/// Dossier par défaut contenant les transcripts d'agy.
pub fn default_agy_brain_dir() -> PathBuf {
    util::home_dir().join(".gemini").join("antigravity-cli").join("brain")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UpsertOutcome {
    Appended,
    Replaced,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstructionTarget {
    pub label: &'static str,
    pub path: PathBuf,
}

/// Dossier du protocole générique (§4.1).
pub fn agents_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("SIDETTY_AGENTS_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir).join("sidetty").join("agents");
    }
    util::home_dir().join(".local").join("state").join("sidetty").join("agents")
}

/// Dossier de configuration de Claude Code (§3).
pub fn claude_config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    util::home_dir().join(".claude")
}

/// Valeur de `SIDETTY_AGENT_CMD` pour les terminaux (§7).
pub fn agent_cmd() -> String {
    let exe = std::env::current_exe()
        .map(|p| exe_for_agent_cmd(&p))
        .unwrap_or_else(|_| "sidetty-tui".to_string());
    format!("{exe} agent")
}

/// Sous Linux, `current_exe()` lit `/proc/self/exe` : quand le binaire a été remplacé après le
/// démarrage (une recompilation, par exemple), le chemin renvoyé se termine par « (deleted) ».
/// Utilisé tel quel, `$SIDETTY_AGENT_CMD` se découpe alors en `<chemin> (deleted) agent` et la
/// commande échoue. On vise le binaire présent aujourd'hui au même chemin, sinon `sidetty-tui`
/// cherché dans le PATH.
fn exe_for_agent_cmd(path: &Path) -> String {
    let shown = path.display().to_string();
    match shown.strip_suffix(" (deleted)") {
        None => shown,
        Some(original) if Path::new(original).is_file() => original.to_string(),
        Some(_) => "sidetty-tui".to_string(),
    }
}

// ------------------------------------------------------------------ //
// Dates RFC 3339 (sans dépendance) et identifiants
// ------------------------------------------------------------------ //

fn days_to_civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    (y, m as u32, d as u32)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if is_leap(y) { 29 } else { 28 },
        _ => 0,
    }
}

fn civil_to_days(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Formate un horodatage Unix (secondes) en RFC 3339 UTC (`2026-11-27T20:15:30Z`).
pub fn format_rfc3339_utc(epoch_secs: i64) -> String {
    let days = epoch_secs.div_euclid(86_400);
    let rem = epoch_secs.rem_euclid(86_400);
    let (y, m, d) = days_to_civil(days);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// Lit une date RFC 3339 (fraction de seconde et `Z` ou décalage `+HH:MM`/`-HH:MM` acceptés).
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.trim().as_bytes();
    if b.len() < 20 {
        return None;
    }
    let parse_u = |slice: &[u8]| -> Option<u32> {
        if slice.is_empty() || !slice.iter().all(|c| c.is_ascii_digit()) {
            return None;
        }
        std::str::from_utf8(slice).ok()?.parse().ok()
    };
    if b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let year = parse_u(&b[0..4])? as i64;
    let month = parse_u(&b[5..7])?;
    let day = parse_u(&b[8..10])?;
    let hour = parse_u(&b[11..13])?;
    let minute = parse_u(&b[14..16])?;
    let second = parse_u(&b[17..19])?;
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut pos = 19;
    if pos < b.len() && b[pos] == b'.' {
        pos += 1;
        let start = pos;
        while pos < b.len() && b[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos == start {
            return None;
        }
    }
    let tz = &b[pos..];
    let offset_secs: i64 = match tz {
        [b'Z'] | [b'z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
            let oh = parse_u(&[*h1, *h2])?;
            let om = parse_u(&[*m1, *m2])?;
            if oh > 23 || om > 59 {
                return None;
            }
            let total = (oh as i64) * 3600 + (om as i64) * 60;
            if *sign == b'+' { total } else { -total }
        }
        _ => return None,
    };
    let days = civil_to_days(year, month, day);
    let secs = days * 86_400 + (hour as i64) * 3600 + (minute as i64) * 60 + (second.min(59) as i64) - offset_secs;
    Some(secs)
}

/// Génère un identifiant `AAAAMMJJTHHMMSSZ-<6 hexadécimaux>` lu dans `/dev/urandom`.
pub fn generate_agent_id(now_secs: i64) -> String {
    let days = now_secs.div_euclid(86_400);
    let rem = now_secs.rem_euclid(86_400);
    let (y, m, d) = days_to_civil(days);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let mut rand = [0u8; 3];
    let ok = File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut rand)).is_ok();
    if !ok {
        let mix = (std::process::id() as u64) ^ (now_secs as u64).wrapping_mul(2_654_435_761);
        rand = [(mix & 0xff) as u8, ((mix >> 8) & 0xff) as u8, ((mix >> 16) & 0xff) as u8];
    }
    format!("{y:04}{m:02}{d:02}T{hour:02}{min:02}{sec:02}Z-{:02x}{:02x}{:02x}", rand[0], rand[1], rand[2])
}

// ------------------------------------------------------------------ //
// Vivacité des processus (/proc/<pid>/stat)
// ------------------------------------------------------------------ //

/// Analyse `/proc/<pid>/stat` : renvoie `(état, champ 22 starttime)`.
/// Le nom du processus entre parenthèses peut contenir espaces et parenthèses.
pub fn parse_proc_stat(content: &str) -> Option<(char, u64)> {
    let close = content.rfind(')')?;
    let rest = content.get(close + 1..)?;
    let mut fields = rest.split_ascii_whitespace();
    let state = fields.next()?.chars().next()?;
    // Champ 3 = index 0 (state) → champ 22 = index 19 (18 éléments après state).
    let starttime = fields.nth(18)?.parse::<u64>().ok()?;
    Some((state, starttime))
}

/// Lit le champ 22 (`starttime`) de `/proc/<pid>/stat`.
pub fn read_pid_start(pid: u32) -> Option<u64> {
    let content = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_proc_stat(&content).map(|(_, start)| start)
}

/// Vérifie que le processus `pid` existe (non zombie) et que son `pid_start` correspond.
pub fn is_pid_alive(pid: u32, expected_start: Option<u64>) -> bool {
    if pid == 0 {
        return false;
    }
    let Ok(content) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let Some((state, start)) = parse_proc_stat(&content) else {
        return false;
    };
    if matches!(state, 'Z' | 'X') {
        return false;
    }
    expected_start.is_none_or(|expected| expected == start)
}

// ------------------------------------------------------------------ //
// Arrêt d'un agent (SIGTERM / SIGKILL sécurisé par pid_start)
// ------------------------------------------------------------------ //

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopError {
    NotStoppable,
    AlreadyFinished,
    SignalFailed(String),
}

impl StopError {
    /// Message traduit destiné à l'utilisateur (affiché en toast).
    pub fn user_message(&self) -> String {
        match self {
            StopError::NotStoppable => i18n::tr("Cet agent ne peut pas être arrêté depuis sidetty").to_string(),
            StopError::AlreadyFinished => i18n::tr("L'agent est déjà terminé").to_string(),
            StopError::SignalFailed(err) => i18n::trf("Impossible d'arrêter l'agent : {err}", &[("err", err)]),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StopDecision {
    AskTerm,
    AlreadyRequested,
    AskKill,
}

/// Décide l'action à proposer lors d'une demande d'arrêt selon l'instant du dernier SIGTERM.
pub fn stop_decision(last_term_at: Option<Instant>, now: Instant) -> StopDecision {
    match last_term_at {
        None => StopDecision::AskTerm,
        Some(at) if now.saturating_duration_since(at) >= FORCE_STOP_DELAY => StopDecision::AskKill,
        Some(_) => StopDecision::AlreadyRequested,
    }
}

/// Vérifie toutes les conditions de sécurité avant l'arrêt et renvoie le PID cible.
pub fn stop_target(agent: &Agent) -> Result<u32, StopError> {
    if agent.source != AgentSource::Generic {
        return Err(StopError::NotStoppable);
    }
    if agent.state != AgentState::Running {
        return Err(StopError::AlreadyFinished);
    }
    let (Some(pid), Some(pid_start)) = (agent.pid, agent.pid_start) else {
        return Err(StopError::NotStoppable);
    };
    if pid < 2 || pid > i32::MAX as u32 || pid == std::process::id() {
        return Err(StopError::NotStoppable);
    }
    if !is_pid_alive(pid, Some(pid_start)) {
        return Err(StopError::AlreadyFinished);
    }
    Ok(pid)
}

/// Envoie SIGTERM (ou SIGKILL si `force`) uniquement au PID vérifié de l'agent.
pub fn stop_agent(agent: &Agent, force: bool) -> Result<(), StopError> {
    let pid = stop_target(agent)?;
    let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
    let rc = unsafe { libc::kill(pid as libc::pid_t, sig) };
    if rc == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::ESRCH) {
        return Err(StopError::AlreadyFinished);
    }
    Err(StopError::SignalFailed(err.to_string()))
}

// ------------------------------------------------------------------ //
// Chemins, encodage Claude Code, nettoyage de texte
// ------------------------------------------------------------------ //

/// Encodage des chemins utilisé par Claude Code dans `projects/` :
/// chaque caractère non alphanumérique devient `-`.
pub fn encode_claude_path(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn normalize_path(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// Teste si `candidate` est `project` ou un sous-dossier de `project` (par composants).
#[cfg(test)]
pub fn path_is_within(candidate: &Path, project: &Path) -> bool {
    let cand = normalize_path(candidate);
    let proj = normalize_path(project);
    cand.starts_with(&proj)
}

/// Renvoie le projet ouvert le plus profond contenant `candidate`.
pub fn match_project(candidate: &Path, projects: &[PathBuf]) -> Option<PathBuf> {
    let cand = normalize_path(candidate);
    let mut best: Option<(usize, &PathBuf)> = None;
    for p in projects {
        let norm_p = normalize_path(p);
        if cand.starts_with(&norm_p) {
            let depth = norm_p.components().count();
            if best.is_none_or(|(d, _)| depth > d) {
                best = Some((depth, p));
            }
        }
    }
    best.map(|(_, p)| p.clone())
}

/// Nettoie un texte pour affichage : retire les caractères de contrôle, borne la longueur.
pub fn sanitize_text(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for c in input.chars() {
        if c == '\n' || c == '\r' || c == '\t' {
            out.push(' ');
        } else if !c.is_control() {
            out.push(c);
        }
    }
    let trimmed = out.trim();
    truncate_chars(trimmed, max_chars)
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// Vérifie qu'un nom de fichier de journal est sûr (pas de `/`, pas de `..`, dans le dossier).
pub fn is_safe_log_filename(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    !name.contains('/') && !name.contains('\\') && !name.contains('\0')
}

fn mtime_secs(path: &Path) -> Option<i64> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    modified.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

/// Formate une durée courte (`40 s`, `3 min`, `2 h`).
pub fn format_duration(secs: i64) -> String {
    let s = secs.max(0) as u64;
    if s < 60 {
        i18n::trf("{n} s", &[("n", &s.to_string())])
    } else if s < 3600 {
        i18n::tr_n("{n} min", "{n} min", s / 60, &[])
    } else {
        i18n::tr_n("{n} h", "{n} h", s / 3600, &[])
    }
}

/// Libellé court d'état pour les info-bulles et sous-titres.
pub fn state_label(agent: &Agent, now: i64) -> String {
    match agent.state {
        AgentState::Running => i18n::tr("en cours").into(),
        AgentState::Succeeded => i18n::tr("réussi").into(),
        AgentState::Failed => i18n::tr("échec").into(),
        AgentState::Cancelled => i18n::tr("arrêté").into(),
        AgentState::Interrupted => i18n::tr("interrompu").into(),
        AgentState::Stale => {
            let dur = format_duration(now - agent.last_activity);
            i18n::trf("sans nouvelles depuis {duration}", &[("duration", &dur)])
        }
    }
}

/// Ligne de fin affichée en bas d'un onglet quand l'agent n'est plus actif (§2.2).
pub fn end_line(agent: &Agent, now: i64) -> Option<LogEntry> {
    let text = match agent.state {
        AgentState::Running => return None,
        AgentState::Succeeded => {
            let dur = format_duration(agent.duration_secs(now));
            i18n::trf("✓ Terminé en {duration}", &[("duration", &dur)])
        }
        AgentState::Failed => match agent.exit_code {
            Some(code) => i18n::trf("✗ Code de sortie {code}", &[("code", &code.to_string())]),
            None => i18n::tr("✗ Échec").into(),
        },
        AgentState::Cancelled => i18n::tr("■ Arrêté par l'utilisateur").into(),
        AgentState::Interrupted => i18n::tr("? Interrompu").into(),
        AgentState::Stale => {
            let dur = format_duration(now - agent.last_activity);
            i18n::trf("? Plus de nouvelles depuis {duration}", &[("duration", &dur)])
        }
    };
    Some(LogEntry { kind: EntryKind::End, text })
}

/// Remplace le texte de la dernière ligne de fin quand l'état final de l'agent arrive après
/// elle (processus vu mort avant que le lanceur n'écrive `succeeded` ou `cancelled`).
/// Renvoie vrai si une ligne a changé.
pub fn refresh_end_entry(entries: &mut [LogEntry], agent: &Agent, now: i64) -> bool {
    let Some(fresh) = end_line(agent, now) else { return false };
    match entries.iter_mut().rev().find(|e| e.kind == EntryKind::End) {
        Some(entry) if entry.text != fresh.text => {
            entry.text = fresh.text;
            true
        }
        _ => false,
    }
}

// ------------------------------------------------------------------ //
// Source A — sous-agents de Claude Code (§3)
// ------------------------------------------------------------------ //

fn read_first_claude_entry(jsonl_path: &Path) -> Option<(PathBuf, Option<i64>)> {
    let file = File::open(jsonl_path).ok()?;
    // Lecture ligne par ligne (balayage toutes les secondes) : le `cwd` est en général dans la
    // toute première ligne ; au plus 20 lignes et 256 Kio.
    let reader = BufReader::new(file.take(256 * 1024));
    for line in reader.split(b'\n').take(20) {
        let Ok(line) = line else { break };
        let line = String::from_utf8_lossy(&line);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(cwd) = val.get("cwd").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let ts = val.get("timestamp").and_then(Value::as_str).and_then(parse_rfc3339);
            return Some((PathBuf::from(cwd), ts));
        }
    }
    None
}

#[cfg(test)]
pub fn scan_claude_agents(claude_dir: &Path, projects: &[PathBuf], now: i64) -> Vec<Agent> {
    scan_claude_agents_in(claude_dir, projects, projects, now)
}

/// Balaye les sessions des projets `scan`, mais rattache chaque agent au plus profond de **tous**
/// les projets ouverts (`all`) : un balayage limité au projet actif donne le même rattachement
/// qu'un balayage complet. Seuls les agents rattachés à un projet de `scan` sont renvoyés.
fn scan_claude_agents_in(claude_dir: &Path, scan: &[PathBuf], all: &[PathBuf], now: i64) -> Vec<Agent> {
    let projects = scan;
    if projects.is_empty() {
        return Vec::new();
    }
    let projects_root = claude_dir.join("projects");
    let Ok(entries) = fs::read_dir(&projects_root) else {
        return Vec::new();
    };
    let mut encoded_prefixes: Vec<String> = Vec::with_capacity(projects.len() * 2);
    for p in projects {
        let raw = encode_claude_path(p);
        if !encoded_prefixes.contains(&raw) {
            encoded_prefixes.push(raw);
        }
        let norm = encode_claude_path(&normalize_path(p));
        if !encoded_prefixes.contains(&norm) {
            encoded_prefixes.push(norm);
        }
    }
    let mut out = Vec::new();

    for proj_entry in entries.flatten() {
        let Ok(ft) = proj_entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let Some(dir_name) = proj_entry.file_name().into_string().ok() else {
            continue;
        };
        if !encoded_prefixes.iter().any(|pref| dir_name.starts_with(pref)) {
            continue;
        }
        let Ok(sessions) = fs::read_dir(proj_entry.path()) else {
            continue;
        };
        for sess_entry in sessions.flatten() {
            let Ok(sft) = sess_entry.file_type() else { continue };
            if !sft.is_dir() {
                continue;
            }
            let session_path = sess_entry.path();
            let subagents_dir = session_path.join("subagents");
            if !subagents_dir.is_dir() {
                continue;
            }
            let sess_mtime = mtime_secs(&session_path).unwrap_or(0);
            let sub_mtime = mtime_secs(&subagents_dir).unwrap_or(0);
            if sess_mtime.max(sub_mtime) < now - SESSION_MAX_AGE_SECS {
                continue;
            }
            let session_id = sess_entry.file_name().to_string_lossy().into_owned();
            let Ok(files) = fs::read_dir(&subagents_dir) else {
                continue;
            };
            for file_entry in files.flatten() {
                let fname = file_entry.file_name().to_string_lossy().into_owned();
                let Some(agent_id) = fname.strip_prefix("agent-").and_then(|s| s.strip_suffix(".meta.json")) else {
                    continue;
                };
                if agent_id.is_empty() {
                    continue;
                }
                let meta_path = file_entry.path();
                let log_path = subagents_dir.join(format!("agent-{agent_id}.jsonl"));
                if !log_path.is_file() {
                    continue;
                }
                let Ok(meta_text) = fs::read_to_string(&meta_path) else {
                    continue;
                };
                let Ok(meta) = serde_json::from_str::<Value>(&meta_text) else {
                    continue;
                };
                let Some(meta_obj) = meta.as_object() else {
                    continue;
                };
                let Some((cwd, first_ts)) = read_first_claude_entry(&log_path) else {
                    continue;
                };
                let Some(matched_project) = match_project(&cwd, all).filter(|p| scan.contains(p)) else {
                    continue;
                };
                let meta_mtime = mtime_secs(&meta_path).unwrap_or(now);
                let log_mtime = mtime_secs(&log_path).unwrap_or(meta_mtime);
                let last_activity = meta_mtime.max(log_mtime);
                let started_at = first_ts.unwrap_or_else(|| meta_mtime.min(log_mtime));

                let finished = meta_obj.get("finished").and_then(Value::as_bool).unwrap_or(false);
                let stopped = meta_obj.get("stoppedByUser").and_then(Value::as_bool).unwrap_or(false);
                let state = if finished && stopped {
                    AgentState::Cancelled
                } else if finished {
                    AgentState::Succeeded
                } else if now - last_activity < STALE_SECS {
                    AgentState::Running
                } else {
                    AgentState::Stale
                };
                let ended_at = if finished { Some(meta_mtime) } else { None };
                let agent_type = meta_obj
                    .get("agentType")
                    .and_then(Value::as_str)
                    .map(|s| sanitize_text(s, 40))
                    .filter(|s| !s.is_empty());
                let raw_name = meta_obj
                    .get("description")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| agent_type.as_deref())
                    .unwrap_or(agent_id);
                let name = sanitize_text(raw_name, 60);
                let model = meta_obj
                    .get("model")
                    .or_else(|| meta_obj.get("pickedEffortModel"))
                    .and_then(Value::as_str)
                    .map(|s| sanitize_text(s, 60))
                    .filter(|s| !s.is_empty());

                out.push(Agent {
                    key: format!("claude:{session_id}:{agent_id}"),
                    id: agent_id.to_string(),
                    source: AgentSource::ClaudeCode,
                    name,
                    tool: "claude".to_string(),
                    agent_type,
                    model,
                    project: matched_project,
                    cwd: Some(cwd),
                    command: Vec::new(),
                    state,
                    started_at,
                    ended_at,
                    last_activity,
                    exit_code: None,
                    log_path,
                    log_format: LogFormat::ClaudeJsonl,
                    pid: None,
                    pid_start: None,
                });
            }
        }
    }
    out
}

// ------------------------------------------------------------------ //
// Source B — protocole générique sidetty (§4)
// ------------------------------------------------------------------ //

#[cfg(test)]
pub fn scan_generic_agents(dir: &Path, projects: &[PathBuf], now: i64) -> Vec<Agent> {
    scan_generic_agents_in(dir, projects, projects, now)
}

/// Même règle que `scan_claude_agents_in` : rattachement parmi tous les projets ouverts.
fn scan_generic_agents_in(dir: &Path, scan: &[PathBuf], all: &[PathBuf], now: i64) -> Vec<Agent> {
    if scan.is_empty() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let sub_dir = entry.path();
        let json_path = sub_dir.join("agent.json");
        let Ok(raw) = fs::read_to_string(&json_path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(obj) = val.as_object() else {
            continue;
        };
        if obj.get("protocol").and_then(Value::as_u64) != Some(1) {
            continue;
        }
        let Some(id) = obj.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(raw_name) = obj.get("name").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let Some(raw_project) = obj.get("project").and_then(Value::as_str).filter(|s| s.starts_with('/')) else {
            continue;
        };
        let Some(started_at) = obj.get("started_at").and_then(Value::as_str).and_then(parse_rfc3339) else {
            continue;
        };
        let Some(raw_state) = obj.get("state").and_then(Value::as_str) else {
            continue;
        };
        let Some(log_name) = obj.get("log").and_then(Value::as_str) else {
            continue;
        };
        if !is_safe_log_filename(log_name) {
            continue;
        }
        let log_path = sub_dir.join(log_name);
        let is_symlink = fs::symlink_metadata(&log_path).is_ok_and(|m| m.file_type().is_symlink());
        if let Ok(canon_dir) = sub_dir.canonicalize() {
            match log_path.canonicalize() {
                Ok(canon_log) => {
                    if !canon_log.starts_with(&canon_dir) {
                        continue;
                    }
                }
                Err(_) if is_symlink => continue,
                Err(_) => {}
            }
        }
        let Some(matched_project) = match_project(Path::new(raw_project), all).filter(|p| scan.contains(p)) else {
            continue;
        };

        let json_mtime = mtime_secs(&json_path).unwrap_or(now);
        let log_mtime = mtime_secs(&log_path).unwrap_or(json_mtime);
        let last_activity = json_mtime.max(log_mtime);

        let pid = obj.get("pid").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).filter(|&p| p > 0);
        let pid_start = obj.get("pid_start").and_then(Value::as_u64);
        let state = match raw_state {
            "succeeded" => AgentState::Succeeded,
            "failed" => AgentState::Failed,
            "cancelled" => AgentState::Cancelled,
            "running" => match pid {
                Some(p) => {
                    if is_pid_alive(p, pid_start) {
                        AgentState::Running
                    } else {
                        AgentState::Interrupted
                    }
                }
                None => {
                    if now - last_activity < STALE_SECS {
                        AgentState::Running
                    } else {
                        AgentState::Stale
                    }
                }
            },
            _ => continue,
        };

        let ended_at = obj.get("ended_at").and_then(Value::as_str).and_then(parse_rfc3339);
        let exit_code = obj.get("exit_code").and_then(Value::as_i64).and_then(|v| i32::try_from(v).ok());
        let tool = obj
            .get("tool")
            .and_then(Value::as_str)
            .map(|s| sanitize_text(s, 30))
            .unwrap_or_default();
        let model = obj
            .get("model")
            .and_then(Value::as_str)
            .map(|s| sanitize_text(s, 60))
            .filter(|s| !s.is_empty());
        let cwd = obj.get("cwd").and_then(Value::as_str).filter(|s| !s.is_empty()).map(PathBuf::from);
        let command: Vec<String> = obj
            .get("command")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(String::from).collect())
            .unwrap_or_default();
        let log_format = match obj.get("log_format").and_then(Value::as_str) {
            Some("stream-json") => LogFormat::StreamJson,
            _ => LogFormat::Text,
        };

        out.push(Agent {
            key: format!("generic:{id}"),
            id: id.to_string(),
            source: AgentSource::Generic,
            name: sanitize_text(raw_name, 60),
            tool,
            agent_type: None,
            model,
            project: matched_project,
            cwd,
            command,
            state,
            started_at,
            ended_at,
            last_activity,
            exit_code,
            log_path,
            log_format,
            pid,
            pid_start,
        });
    }
    out
}

/// Balaye les deux sources pour les projets `scan` et regroupe les agents par projet, triés ;
/// le rattachement tient compte de tous les projets ouverts (`all`).
pub fn scan_all(claude_dir: &Path, generic_dir: &Path, scan: &[PathBuf], all: &[PathBuf], now: i64) -> HashMap<PathBuf, Vec<Agent>> {
    let mut by_project: HashMap<PathBuf, Vec<Agent>> = HashMap::new();
    for p in scan {
        by_project.insert(p.clone(), Vec::new());
    }
    let mut found = scan_claude_agents_in(claude_dir, scan, all, now);
    found.extend(scan_generic_agents_in(generic_dir, scan, all, now));
    for agent in found {
        by_project.entry(agent.project.clone()).or_default().push(agent);
    }
    for list in by_project.values_mut() {
        sort_agents(list);
    }
    by_project
}

/// Tri : actifs d'abord, puis du plus récent au plus ancien.
pub fn sort_agents(agents: &mut [Agent]) {
    agents.sort_by(|a, b| {
        b.state
            .is_active()
            .cmp(&a.state.is_active())
            .then_with(|| b.started_at.cmp(&a.started_at))
            .then_with(|| a.key.cmp(&b.key))
    });
}

/// Nombre d'agents actifs (pour le titre et le badge `⚙ N`).
pub fn active_count(agents: &[Agent]) -> usize {
    agents.iter().filter(|a| a.state.is_active()).count()
}

/// Règles d'affichage du carré (§2.1) : visible si actif ou dans le délai de grâce (30 s),
/// liste les actifs + terminés depuis moins de 10 min, triés.
pub fn panel_agents<'a>(agents: &'a [Agent], last_active_seen: Option<i64>, now: i64) -> Vec<&'a Agent> {
    let has_active = agents.iter().any(|a| a.state.is_active());
    let in_grace = last_active_seen.is_some_and(|t| now - t < GRACE_SECS);
    if !has_active && !in_grace {
        return Vec::new();
    }
    let mut visible: Vec<&Agent> = agents
        .iter()
        .filter(|a| a.state.is_active() || now - a.finished_at() <= RECENT_FINISHED_SECS)
        .collect();
    visible.sort_by(|a, b| {
        b.state
            .is_active()
            .cmp(&a.state.is_active())
            .then_with(|| b.started_at.cmp(&a.started_at))
            .then_with(|| a.key.cmp(&b.key))
    });
    visible
}

/// Les 20 derniers agents du projet, tous états confondus (§2.4).
pub fn history_agents(agents: &[Agent]) -> Vec<&Agent> {
    let mut list: Vec<&Agent> = agents.iter().collect();
    list.sort_by(|a, b| {
        b.state
            .is_active()
            .cmp(&a.state.is_active())
            .then_with(|| b.started_at.cmp(&a.started_at))
            .then_with(|| a.key.cmp(&b.key))
    });
    list.truncate(HISTORY_LIMIT);
    list
}

// ------------------------------------------------------------------ //
// Nettoyage (§4.3)
// ------------------------------------------------------------------ //

/// Vrai si `name` a la forme d'un identifiant d'agent (`AAAAMMJJTHHMMSSZ-xxxxxx`).
pub fn is_agent_id(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 23
        && b[..8].iter().all(u8::is_ascii_digit)
        && b[8] == b'T'
        && b[9..15].iter().all(u8::is_ascii_digit)
        && b[15] == b'Z'
        && b[16] == b'-'
        && b[17..].iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
}

/// Supprime les sous-dossiers d'agents génériques terminés/interrompus depuis plus de
/// `retention_days` jours. Ne supprime jamais un agent en cours vivant, ni un dossier dont le nom
/// n'est pas un identifiant d'agent (si `SIDETTY_AGENTS_DIR` désigne par erreur un dossier
/// existant, rien d'autre n'y est effacé), ni un lien symbolique.
pub fn cleanup_agents(dir: &Path, retention_days: u64, now: i64) {
    let cutoff = now - (retention_days.max(1) as i64) * 86_400;
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        // `file_type()` ne suit pas les liens symboliques.
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() || !entry.file_name().to_str().is_some_and(is_agent_id) {
            continue;
        }
        let sub_dir = entry.path();
        let json_path = sub_dir.join("agent.json");
        let parsed = fs::read_to_string(&json_path).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
        let dir_mtime = mtime_secs(&sub_dir).unwrap_or(now);
        let json_mtime = mtime_secs(&json_path).unwrap_or(dir_mtime);

        if let Some(obj) = parsed.as_ref().and_then(Value::as_object) {
            let log_mtime = obj
                .get("log")
                .and_then(Value::as_str)
                .filter(|s| is_safe_log_filename(s))
                .and_then(|name| mtime_secs(&sub_dir.join(name)))
                .unwrap_or(json_mtime);
            let last_activity = json_mtime.max(log_mtime);
            let raw_state = obj.get("state").and_then(Value::as_str).unwrap_or("");
            if raw_state == "running" {
                let pid = obj.get("pid").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).filter(|&p| p > 0);
                let pid_start = obj.get("pid_start").and_then(Value::as_u64);
                match pid {
                    Some(p) if is_pid_alive(p, pid_start) => continue,
                    None if now - last_activity < STALE_SECS => continue,
                    _ => {}
                }
            }
            let ref_ts = obj
                .get("ended_at")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339)
                .unwrap_or(last_activity);
            if ref_ts < cutoff {
                let _ = fs::remove_dir_all(&sub_dir);
            }
        } else if dir_mtime < cutoff {
            let _ = fs::remove_dir_all(&sub_dir);
        }
    }
}

// ------------------------------------------------------------------ //
// Rendu des journaux et lecture incrémentale (§2.2)
// ------------------------------------------------------------------ //

/// Retire les séquences ANSI (CSI, OSC et échappements courts).
pub fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    i += 2;
                    while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    continue;
                }
                b']' => {
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                0x40..=0x5f => {
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Nettoie une ligne de texte brut : ANSI retiré, `\r` (dernier segment), longueur ≤ 4 000.
pub fn clean_text_line(raw: &str) -> String {
    let stripped = strip_ansi(raw);
    let no_trailing_cr = stripped.trim_end_matches('\r');
    let last_seg = no_trailing_cr.rsplit('\r').next().unwrap_or("");
    let mut out = String::with_capacity(last_seg.len());
    for c in last_seg.chars() {
        if c == '\t' {
            out.push_str("    ");
        } else if !c.is_control() {
            out.push(c);
        }
    }
    truncate_chars(&out, MAX_LINE_CHARS)
}

/// Nettoie un texte Markdown : ANSI retiré, `\r\n` → `\n`, caractères de contrôle retirés sauf `\n` et `\t`.
pub fn clean_markdown_text(raw: &str) -> String {
    let stripped = strip_ansi(raw).replace("\r\n", "\n");
    let mut out = String::with_capacity(stripped.len());
    for c in stripped.chars() {
        if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

/// Nettoie un résumé d'outil ou un titre de tâche : chaque suite d'espaces (dont `\n` et `\t`)
/// devient une seule espace, caractères de contrôle et ANSI retirés, longueur bornée.
pub fn clean_summary(raw: &str, max_chars: usize) -> String {
    let stripped = strip_ansi(raw);
    let mut out = String::with_capacity(stripped.len());
    let mut in_ws = true;
    for c in stripped.chars() {
        if c.is_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else if !c.is_control() {
            out.push(c);
            in_ws = false;
        }
    }
    let trimmed = out.trim_end();
    truncate_chars(trimmed, max_chars)
}

/// Extrait la consigne depuis `command` (§2.1) : l'élément le plus long (hors `command[0]`)
/// contenant au moins un caractère d'espacement et ne commençant pas par `-`.
pub fn prompt_from_command(command: &[String]) -> Option<String> {
    let mut best: Option<(&str, usize)> = None;
    for arg in command.iter().skip(1) {
        if arg.starts_with('-') || !arg.chars().any(char::is_whitespace) {
            continue;
        }
        let len = arg.chars().count();
        if best.is_none_or(|(_, best_len)| len > best_len) {
            best = Some((arg.as_str(), len));
        }
    }
    best.map(|(s, _)| clean_markdown_text(s)).filter(|s| !s.is_empty())
}

/// Vérifie qu'un `conversation_id` d'agy correspond à `^[0-9A-Za-z-]{1,64}$`.
pub fn is_valid_conversation_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Cherche le transcript d'une conversation agy sous `brain_dir`, en refusant tout lien
/// symbolique sortant du dossier `brain_dir` canonique (§2.4).
pub fn find_agy_transcript(brain_dir: &Path, conv_id: &str) -> Option<PathBuf> {
    if !is_valid_conversation_id(conv_id) {
        return None;
    }
    let canon_brain = brain_dir.canonicalize().ok()?;
    let logs_dir = brain_dir.join(conv_id).join(".system_generated").join("logs");
    for fname in ["transcript_full.jsonl", "transcript.jsonl"] {
        let candidate = logs_dir.join(fname);
        if let Ok(canon) = candidate.canonicalize() {
            if canon.starts_with(&canon_brain) && canon.is_file() {
                return Some(canon);
            }
        }
    }
    None
}

fn format_task_list(tool_name: &str, tasks: &[(char, String)]) -> String {
    let mut lines = Vec::with_capacity(tasks.len().min(MAX_TASK_ITEMS) + 2);
    lines.push(tool_name.to_string());
    for (sym, title) in tasks.iter().take(MAX_TASK_ITEMS) {
        lines.push(format!("{sym} {title}"));
    }
    if tasks.len() > MAX_TASK_ITEMS {
        let extra = (tasks.len() - MAX_TASK_ITEMS) as u64;
        lines.push(i18n::tr_n("… ({n} tâche de plus)", "… ({n} tâches de plus)", extra, &[]));
    }
    lines.join("\n")
}

fn claude_tool_entry_text(name: &str, input: Option<&Value>) -> String {
    let clean_name = sanitize_text(name, 80);
    let display_name = if clean_name.is_empty() { "?" } else { clean_name.as_str() };
    let obj = input.and_then(Value::as_object);
    if display_name == "TodoWrite" {
        if let Some(todos) = obj.and_then(|o| o.get("todos")).and_then(Value::as_array) {
            let mut tasks = Vec::new();
            for item in todos {
                let Some(to) = item.as_object() else { continue };
                let Some(content) = to.get("content").and_then(Value::as_str) else { continue };
                let sym = match to.get("status").and_then(Value::as_str) {
                    Some("completed") => '✓',
                    Some("in_progress") => '▸',
                    _ => '○',
                };
                tasks.push((sym, clean_summary(content, MAX_TOOL_SUMMARY_CHARS)));
            }
            return format_task_list(display_name, &tasks);
        }
    }
    let specific = match display_name {
        "Bash" => obj.and_then(|o| o.get("command")).and_then(Value::as_str),
        "Read" | "Edit" | "Write" => obj
            .and_then(|o| o.get("file_path").or_else(|| o.get("path")))
            .and_then(Value::as_str),
        "Grep" | "Glob" => obj.and_then(|o| o.get("pattern")).and_then(Value::as_str),
        "WebFetch" => obj.and_then(|o| o.get("url")).and_then(Value::as_str),
        "Agent" => obj.and_then(|o| o.get("description")).and_then(Value::as_str),
        _ => None,
    };
    let raw = match specific {
        Some(s) => s.to_string(),
        None => match input {
            Some(v) if !v.is_null() => serde_json::to_string(v).unwrap_or_default(),
            _ => String::new(),
        },
    };
    let summary = clean_summary(&raw, MAX_TOOL_SUMMARY_CHARS);
    if summary.is_empty() {
        display_name.to_string()
    } else {
        format!("{display_name} {summary}")
    }
}

/// Résumé d'un appel d'outil agy (`update_steps` en liste de tâches, ou clé prioritaire / `toolSummary` / JSON compact).
pub fn agy_tool_entry_text(name: &str, args: Option<&Value>) -> String {
    const PRIORITY_KEYS: [&str; 12] = [
        "CommandLine", "Path", "AbsolutePath", "TargetFile", "DirectoryPath",
        "SearchPath", "SearchDirectory", "Query", "query", "Pattern", "Url", "Action",
    ];
    const EXCLUDED_KEYS: [&str; 3] = ["toolAction", "toolSummary", "WaitMsBeforeAsync"];

    let clean_name = sanitize_text(name, 80);
    let display_name = if clean_name.is_empty() { "?" } else { clean_name.as_str() };
    let obj = args.and_then(Value::as_object);
    if display_name == "update_steps" {
        if let Some(steps) = obj.and_then(|o| o.get("steps")).and_then(Value::as_array) {
            let mut tasks = Vec::new();
            for item in steps {
                let Some(so) = item.as_object() else { continue };
                let Some(title) = so.get("title").and_then(Value::as_str) else { continue };
                let sym = match so.get("status").and_then(Value::as_str) {
                    Some("done") => '✓',
                    Some("in_progress") => '▸',
                    _ => '○',
                };
                tasks.push((sym, clean_summary(title, MAX_TOOL_SUMMARY_CHARS)));
            }
            return format_task_list(display_name, &tasks);
        }
    }
    let raw = if let Some(o) = obj {
        let found = PRIORITY_KEYS
            .iter()
            .find_map(|k| o.get(*k).and_then(Value::as_str).filter(|s| !s.trim().is_empty()));
        if let Some(s) = found {
            s.to_string()
        } else if let Some(s) = o.get("toolSummary").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
            s.to_string()
        } else {
            let mut filtered = Map::new();
            for (k, v) in o {
                if !EXCLUDED_KEYS.contains(&k.as_str()) {
                    filtered.insert(k.clone(), v.clone());
                }
            }
            if filtered.is_empty() {
                String::new()
            } else {
                serde_json::to_string(&Value::Object(filtered)).unwrap_or_default()
            }
        }
    } else if let Some(v) = args.filter(|v| !v.is_null()) {
        serde_json::to_string(v).unwrap_or_default()
    } else {
        String::new()
    };
    let summary = clean_summary(&raw, MAX_TOOL_SUMMARY_CHARS);
    if summary.is_empty() {
        display_name.to_string()
    } else {
        format!("{display_name} {summary}")
    }
}

/// Nettoie et borne une sortie d'outil (§2.6) : retire les en-têtes `Created At:` / `Completed At:`,
/// normalise les fins de ligne, nettoie chaque ligne et garde au plus 12 lignes.
fn format_tool_result_str(raw: &str) -> Option<String> {
    let normalized = raw.replace("\r\n", "\n");
    let mut lines = normalized.split('\n').peekable();
    while let Some(&line) = lines.peek() {
        if line.starts_with("Created At: ") || line.starts_with("Completed At: ") {
            lines.next();
        } else {
            break;
        }
    }
    let rest: Vec<&str> = lines.collect();
    let joined = rest.join("\n");
    let trimmed = joined.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    let all_lines: Vec<&str> = trimmed.split('\n').collect();
    let mut out: Vec<String> = all_lines.iter().take(MAX_TOOL_RESULT_LINES).map(|l| clean_text_line(l)).collect();
    if all_lines.len() > MAX_TOOL_RESULT_LINES {
        let extra = (all_lines.len() - MAX_TOOL_RESULT_LINES) as u64;
        out.push(i18n::tr_n("… ({n} ligne de plus)", "… ({n} lignes de plus)", extra, &[]));
    }
    Some(out.join("\n"))
}

fn extract_claude_tool_result(content: Option<&Value>) -> Option<String> {
    let raw = match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                let o = item.as_object()?;
                if o.get("type").and_then(Value::as_str) == Some("text") {
                    o.get("text").and_then(Value::as_str)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    format_tool_result_str(&raw)
}

/// Commande lisible d'un `command_execution` de Codex : `/bin/bash -lc '…'` devient `…`.
fn unwrap_shell_command(command: &str) -> String {
    if let Ok(argv) = crate::config::split_command(command) {
        if let [shell, flag, script] = argv.as_slice() {
            let name = shell.rsplit('/').next().unwrap_or("");
            if matches!(name, "bash" | "sh" | "zsh") && matches!(flag.as_str(), "-lc" | "-c") {
                return script.clone();
            }
        }
    }
    command.to_string()
}

/// Texte d'un appel d'outil de Codex, ou `None` si l'élément n'a rien d'utile à montrer.
fn codex_tool_entry_text(item_type: &str, item: &Map<String, Value>) -> Option<String> {
    let field = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or("");
    let (name, raw) = match item_type {
        "command_execution" => ("shell".to_string(), unwrap_shell_command(field("command"))),
        "file_change" => {
            let changes = item.get("changes").and_then(Value::as_array)?;
            let files: Vec<String> = changes
                .iter()
                .filter_map(|change| {
                    let path = change.get("path").and_then(Value::as_str)?;
                    Some(match change.get("kind").and_then(Value::as_str) {
                        Some(kind @ ("add" | "delete")) => format!("{path} ({kind})"),
                        _ => path.to_string(),
                    })
                })
                .collect();
            ("edit".to_string(), files.join(", "))
        }
        "mcp_tool_call" => {
            let args = match item.get("arguments") {
                Some(v) if !v.is_null() => serde_json::to_string(v).unwrap_or_default(),
                _ => String::new(),
            };
            (format!("{}.{}", field("server"), field("tool")), args)
        }
        "collab_tool_call" => (field("tool").to_string(), field("prompt").to_string()),
        "web_search" => ("web_search".to_string(), field("query").to_string()),
        // `exec` ne fait qu'envelopper les autres éléments, qui arrivent à part avec leur détail.
        "tool_call" if field("tool") != "exec" => (field("tool").to_string(), String::new()),
        _ => return None,
    };
    let clean_name = sanitize_text(&name, 80);
    let display_name = if clean_name.is_empty() { "?" } else { clean_name.as_str() };
    let summary = clean_summary(&raw, MAX_TOOL_SUMMARY_CHARS);
    Some(if summary.is_empty() { display_name.to_string() } else { format!("{display_name} {summary}") })
}

/// Raison d'échec portée par le `result` d'agy (crédits épuisés, réseau, interruption…).
fn agy_failure_reason(result: &Map<String, Value>) -> Option<String> {
    if result.get("status").and_then(Value::as_str) == Some("SUCCESS") {
        return None;
    }
    result.get("error").and_then(Value::as_str).and_then(format_tool_result_str)
}

/// Dernier événement `result` d'un flux agy, cherché dans les 2 derniers Mio du journal.
fn read_agy_result(path: &Path) -> Option<Map<String, Value>> {
    let mut file = File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(MAX_INITIAL_LOG_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_INITIAL_LOG_BYTES).read_to_end(&mut buf).ok()?;
    buf.rsplit(|&b| b == b'\n').find_map(|line| {
        let line = line.trim_ascii();
        if !line.starts_with(b"{") {
            return None;
        }
        let Ok(Value::Object(mut obj)) = serde_json::from_slice::<Value>(line) else {
            return None;
        };
        if obj.get("event").and_then(Value::as_str) != Some("result") {
            return None;
        }
        match obj.remove("result") {
            Some(Value::Object(result)) => Some(result),
            _ => None,
        }
    })
}

fn extract_user_request(content: &str) -> String {
    let slice = if let Some(start) = content.find("<USER_REQUEST>") {
        let after = start + "<USER_REQUEST>".len();
        if let Some(rel_end) = content[after..].find("</USER_REQUEST>") {
            &content[after..after + rel_end]
        } else {
            content
        }
    } else {
        content
    };
    clean_markdown_text(slice).trim().to_string()
}

fn push_entry(out: &mut Vec<LogEntry>, last_kind: &mut Option<EntryKind>, kind: EntryKind, text: String) {
    *last_kind = Some(kind);
    out.push(LogEntry { kind, text });
    prune_entries(out);
}

/// Décode une ligne JSON d'un journal Claude Code (`.jsonl`) ou d'un flux `claude -p`.
fn decode_claude_obj(obj: &Map<String, Value>, stream_mode: bool, seen_prompt: &mut bool, last_kind: &mut Option<EntryKind>, out: &mut Vec<LogEntry>) {
    let Some(line_type) = obj.get("type").and_then(Value::as_str) else {
        return;
    };
    if line_type == "attachment" || line_type.starts_with("api-request") {
        return;
    }
    if stream_mode {
        if matches!(line_type, "system" | "rate_limit_event" | "stream_event") {
            return;
        }
        if line_type == "result" {
            let is_error = obj.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            let subtype = obj.get("subtype").and_then(Value::as_str).unwrap_or("");
            let res_str = obj.get("result").and_then(Value::as_str).unwrap_or("");
            if is_error || subtype != "success" {
                let text = format_tool_result_str(res_str).or_else(|| format_tool_result_str(subtype));
                if let Some(t) = text {
                    push_entry(out, last_kind, EntryKind::Error, t);
                }
            } else if *last_kind != Some(EntryKind::Text) {
                let cleaned = clean_markdown_text(res_str);
                if !cleaned.is_empty() {
                    push_entry(out, last_kind, EntryKind::Text, cleaned);
                }
            }
            return;
        }
    }
    let Some(content) = obj.get("message").and_then(|m| m.get("content")) else {
        return;
    };
    match line_type {
        "user" => match content {
            Value::String(s) => {
                let cleaned = clean_markdown_text(s);
                if !cleaned.is_empty() {
                    let kind = if !*seen_prompt {
                        *seen_prompt = true;
                        EntryKind::Prompt
                    } else {
                        EntryKind::Text
                    };
                    push_entry(out, last_kind, kind, cleaned);
                }
            }
            Value::Array(blocks) => {
                let mut prompt_started_here = false;
                for block in blocks {
                    let Some(b) = block.as_object() else { continue };
                    match b.get("type").and_then(Value::as_str) {
                        Some("tool_result") => {
                            let is_error = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                            if let Some(text) = extract_claude_tool_result(b.get("content")) {
                                let kind = if is_error { EntryKind::Error } else { EntryKind::Result };
                                push_entry(out, last_kind, kind, text);
                            }
                            prompt_started_here = false;
                        }
                        Some("text") => {
                            if let Some(t) = b.get("text").and_then(Value::as_str) {
                                let cleaned = clean_markdown_text(t);
                                if !cleaned.is_empty() {
                                    if !*seen_prompt {
                                        *seen_prompt = true;
                                        prompt_started_here = true;
                                        push_entry(out, last_kind, EntryKind::Prompt, cleaned);
                                    } else if prompt_started_here {
                                        if let Some(last) = out.last_mut() {
                                            last.text.push('\n');
                                            last.text.push_str(&cleaned);
                                        }
                                    } else {
                                        push_entry(out, last_kind, EntryKind::Text, cleaned);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        },
        "assistant" => match content {
            Value::String(s) => {
                let cleaned = clean_markdown_text(s);
                if !cleaned.is_empty() {
                    push_entry(out, last_kind, EntryKind::Text, cleaned);
                }
            }
            Value::Array(blocks) => {
                for block in blocks {
                    let Some(b) = block.as_object() else { continue };
                    match b.get("type").and_then(Value::as_str) {
                        Some("thinking") => {
                            let raw = b.get("thinking").and_then(Value::as_str).unwrap_or("");
                            let cleaned = clean_markdown_text(raw).trim_end().to_string();
                            push_entry(out, last_kind, EntryKind::Thinking, cleaned);
                        }
                        Some("text") => {
                            if let Some(t) = b.get("text").and_then(Value::as_str) {
                                let cleaned = clean_markdown_text(t);
                                if !cleaned.is_empty() {
                                    push_entry(out, last_kind, EntryKind::Text, cleaned);
                                }
                            }
                        }
                        Some("tool_use") => {
                            let name = b.get("name").and_then(Value::as_str).unwrap_or("?");
                            let text = claude_tool_entry_text(name, b.get("input"));
                            push_entry(out, last_kind, EntryKind::Tool, text);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        },
        _ => {}
    }
}

/// Décode une ligne d'un transcript agy (`transcript_full.jsonl` ou `transcript.jsonl`).
fn decode_agy_transcript_obj(obj: &Map<String, Value>, last_kind: &mut Option<EntryKind>, out: &mut Vec<LogEntry>) {
    let Some(step_type) = obj.get("type").and_then(Value::as_str) else {
        return;
    };
    match step_type {
        "USER_INPUT" => {
            if let Some(content) = obj.get("content").and_then(Value::as_str) {
                let prompt = extract_user_request(content);
                if !prompt.is_empty() {
                    push_entry(out, last_kind, EntryKind::Prompt, prompt);
                }
            }
        }
        "PLANNER_RESPONSE" => {
            if let Some(thinking) = obj.get("thinking").and_then(Value::as_str) {
                let cleaned = clean_markdown_text(thinking).trim_end().to_string();
                if !cleaned.is_empty() {
                    push_entry(out, last_kind, EntryKind::Thinking, cleaned);
                }
            }
            if let Some(content) = obj.get("content").and_then(Value::as_str) {
                let cleaned = clean_markdown_text(content).trim().to_string();
                if !cleaned.is_empty() {
                    push_entry(out, last_kind, EntryKind::Text, cleaned);
                }
            }
            if let Some(calls) = obj.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    let Some(co) = call.as_object() else { continue };
                    let name = co.get("name").and_then(Value::as_str).unwrap_or("?");
                    let text = agy_tool_entry_text(name, co.get("args"));
                    push_entry(out, last_kind, EntryKind::Tool, text);
                }
            }
        }
        "GENERIC" => {
            let status = obj.get("status").and_then(Value::as_str).unwrap_or("");
            let is_ok = matches!(status, "DONE" | "RUNNING");
            let content_text = obj.get("content").and_then(Value::as_str).and_then(format_tool_result_str);
            if is_ok {
                if let Some(t) = content_text {
                    push_entry(out, last_kind, EntryKind::Result, t);
                }
            } else {
                let err_text = content_text.or_else(|| obj.get("error").and_then(Value::as_str).and_then(format_tool_result_str));
                if let Some(t) = err_text {
                    push_entry(out, last_kind, EntryKind::Error, t);
                }
            }
        }
        "ERROR_MESSAGE" => {
            if let Some(err) = obj.get("error").and_then(Value::as_str).and_then(format_tool_result_str) {
                push_entry(out, last_kind, EntryKind::Error, err);
            }
        }
        _ => {}
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DecoderMode {
    Undecided,
    AgyPending { conversation_id: String, first_seen: Instant },
    ClaudeCode,
    ClaudeStream,
    AgyStream,
    AgyTranscript,
    CodexStream,
    PlainText,
}

enum LogStart {
    Wait,
    ClaudeStream { model: Option<String> },
    AgyInit { conv_id: String, model: Option<String> },
    CodexStream,
    /// `settled` : assez de lignes lues (ou agent terminé), aucun flux ne commencera plus loin.
    PlainText { settled: bool },
}

/// Reconnaît le premier événement d'un flux `claude -p`, agy ou `codex exec --json`.
fn recognise_start(line: &[u8]) -> Option<LogStart> {
    let line = line.trim_ascii();
    if !line.starts_with(b"{") {
        return None;
    }
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&String::from_utf8_lossy(line)) else {
        return None;
    };
    let clean_model = |v: Option<&Value>| {
        v.and_then(Value::as_str).map(|s| sanitize_text(s, 60)).filter(|s| !s.is_empty())
    };
    let line_type = obj.get("type").and_then(Value::as_str);
    if line_type == Some("system") && obj.get("subtype").and_then(Value::as_str) == Some("init") {
        return Some(LogStart::ClaudeStream { model: clean_model(obj.get("model")) });
    }
    if line_type == Some("thread.started") && obj.get("thread_id").is_some_and(Value::is_string) {
        return Some(LogStart::CodexStream);
    }
    if obj.get("event").and_then(Value::as_str) == Some("init") {
        if let Some(conv_id) = obj.get("conversation_id").and_then(Value::as_str) {
            let model = clean_model(obj.get("init").and_then(|v| v.get("model")));
            return Some(LogStart::AgyInit { conv_id: conv_id.to_string(), model });
        }
    }
    None
}

/// Détecte le format d'un journal générique (§2.2) d'après ses premières lignes : au plus
/// `MAX_DETECT_LINES` lignes non vides et `MAX_DETECT_BYTES` depuis l'octet 0.
fn detect_log_start(path: &Path, eof_flush: bool) -> LogStart {
    let Ok(file) = File::open(path) else {
        return LogStart::Wait;
    };
    let Ok(meta) = file.metadata() else {
        return LogStart::Wait;
    };
    let mut buf = Vec::new();
    if file.take(MAX_DETECT_BYTES).read_to_end(&mut buf).is_err() {
        return LogStart::Wait;
    }

    let mut seen = 0;
    let mut lines = buf.split(|&b| b == b'\n').peekable();
    while let Some(line) = lines.next() {
        // Dernière ligne sans fin de ligne : lue seulement quand l'agent est terminé.
        if lines.peek().is_none() && !eof_flush {
            break;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if let Some(start) = recognise_start(line) {
            return start;
        }
        seen += 1;
        if seen >= MAX_DETECT_LINES {
            break;
        }
    }
    let settled = eof_flush || seen >= MAX_DETECT_LINES || meta.len() > MAX_DETECT_BYTES;
    if seen == 0 && !settled {
        return LogStart::Wait;
    }
    LogStart::PlainText { settled }
}

/// Lecteur incrémental d'un journal d'agent (2 derniers Mio à l'ouverture, détection automatique,
/// décodeurs Claude Code, `claude -p`, agy transcript/flux, `codex exec --json` et texte brut).
#[derive(Clone, Debug)]
pub struct LogTailer {
    pub log_path: PathBuf,
    pub active_path: PathBuf,
    pub source: AgentSource,
    pub command: Vec<String>,
    pub brain_dir: PathBuf,
    pub offset: u64,
    pub initialized: bool,
    pub partial: Vec<u8>,
    pub has_more: bool,
    skip_line: bool,
    pub detected_model: Option<String>,
    mode: DecoderMode,
    seen_prompt: bool,
    last_kind: Option<EntryKind>,
    emitted_tool_steps: HashSet<i64>,
    pending_response: Option<(i64, String)>,
    emitted_items: HashSet<String>,
    last_error: Option<String>,
    agy_result_read: bool,
    /// Texte brut provisoire : taille du journal à la dernière détection, tant qu'un flux peut
    /// encore commencer après des lignes d'avertissement.
    plain_checked_len: Option<u64>,
}

impl LogTailer {
    pub fn new(agent: &Agent) -> Self {
        Self::with_brain_dir(agent, default_agy_brain_dir())
    }

    pub fn with_brain_dir(agent: &Agent, brain_dir: PathBuf) -> Self {
        let mode = match agent.source {
            AgentSource::ClaudeCode => DecoderMode::ClaudeCode,
            AgentSource::Generic => DecoderMode::Undecided,
        };
        Self {
            log_path: agent.log_path.clone(),
            active_path: agent.log_path.clone(),
            source: agent.source,
            command: agent.command.clone(),
            brain_dir,
            offset: 0,
            initialized: false,
            partial: Vec::new(),
            has_more: false,
            skip_line: false,
            detected_model: None,
            mode,
            seen_prompt: false,
            last_kind: None,
            emitted_tool_steps: HashSet::new(),
            pending_response: None,
            emitted_items: HashSet::new(),
            last_error: None,
            agy_result_read: false,
            plain_checked_len: None,
        }
    }

    fn reset_state(&mut self) {
        self.offset = 0;
        self.initialized = false;
        self.partial.clear();
        self.has_more = false;
        self.skip_line = false;
        self.detected_model = None;
        self.active_path = self.log_path.clone();
        self.mode = match self.source {
            AgentSource::ClaudeCode => DecoderMode::ClaudeCode,
            AgentSource::Generic => DecoderMode::Undecided,
        };
        self.seen_prompt = false;
        self.last_kind = None;
        self.emitted_tool_steps.clear();
        self.pending_response = None;
        self.emitted_items.clear();
        self.last_error = None;
        self.agy_result_read = false;
        self.plain_checked_len = None;
    }

    fn emit_command_prompt(&mut self, out: &mut Vec<LogEntry>) {
        if let Some(prompt) = prompt_from_command(&self.command) {
            push_entry(out, &mut self.last_kind, EntryKind::Prompt, prompt);
        }
    }

    fn flush_pending_response(&mut self, out: &mut Vec<LogEntry>) {
        if let Some((_, text)) = self.pending_response.take() {
            let cleaned = clean_markdown_text(&text);
            if !cleaned.is_empty() {
                push_entry(out, &mut self.last_kind, EntryKind::Text, cleaned);
            }
        }
    }

    /// Lit les nouvelles entrées apparues depuis le dernier appel.
    /// Si `eof_flush` est vrai (agent terminé), vide la fin de ligne ou le texte en attente.
    pub fn read_next(&mut self, eof_flush: bool) -> ReadChunk {
        self.read_next_at(eof_flush, Instant::now())
    }

    /// Variante avec horloge explicite (utilisée par les tests du délai d'attente de 10 s).
    pub fn read_next_at(&mut self, eof_flush: bool, now: Instant) -> ReadChunk {
        let mut reset = false;
        if self.initialized {
            if let Ok(meta) = fs::metadata(&self.active_path) {
                if meta.len() < self.offset {
                    reset = true;
                    self.reset_state();
                }
            }
        }

        let mut out = Vec::new();
        let log_len = fs::metadata(&self.log_path).map(|m| m.len()).unwrap_or(0);

        // Un flux qui commence après des avertissements : la vue repart de zéro, bien décodée.
        if self.plain_checked_len.is_some_and(|checked| eof_flush || log_len != checked) {
            match detect_log_start(&self.log_path, eof_flush) {
                LogStart::Wait => {}
                LogStart::PlainText { settled } => self.plain_checked_len = (!settled).then_some(log_len),
                _ => {
                    reset = true;
                    self.reset_state();
                }
            }
        }

        if self.mode == DecoderMode::Undecided {
            match detect_log_start(&self.log_path, eof_flush) {
                LogStart::Wait => return ReadChunk { reset, entries: out },
                LogStart::ClaudeStream { model } => {
                    self.detected_model = model;
                    self.mode = DecoderMode::ClaudeStream;
                    self.seen_prompt = true;
                    self.emit_command_prompt(&mut out);
                }
                LogStart::CodexStream => {
                    self.mode = DecoderMode::CodexStream;
                    self.emit_command_prompt(&mut out);
                }
                LogStart::AgyInit { conv_id, model } => {
                    self.detected_model = model;
                    if is_valid_conversation_id(&conv_id) {
                        self.mode = DecoderMode::AgyPending { conversation_id: conv_id, first_seen: now };
                    } else {
                        self.mode = DecoderMode::AgyStream;
                        self.emit_command_prompt(&mut out);
                    }
                }
                LogStart::PlainText { settled } => {
                    self.mode = DecoderMode::PlainText;
                    self.plain_checked_len = (!settled).then_some(log_len);
                    self.emit_command_prompt(&mut out);
                }
            }
        }

        if let DecoderMode::AgyPending { conversation_id, first_seen } = self.mode.clone() {
            if let Some(transcript_path) = find_agy_transcript(&self.brain_dir, &conversation_id) {
                self.active_path = transcript_path;
                self.mode = DecoderMode::AgyTranscript;
            } else if eof_flush || now.saturating_duration_since(first_seen) >= AGY_TRANSCRIPT_WAIT {
                self.active_path = self.log_path.clone();
                self.mode = DecoderMode::AgyStream;
                self.emit_command_prompt(&mut out);
            } else {
                return ReadChunk { reset, entries: out };
            }
        }

        let Ok(mut file) = File::open(&self.active_path) else {
            return ReadChunk { reset, entries: out };
        };
        let Ok(meta) = file.metadata() else {
            return ReadChunk { reset, entries: out };
        };
        let len = meta.len();
        let start = if self.initialized { self.offset } else { len.saturating_sub(MAX_INITIAL_LOG_BYTES) };
        if start == self.offset && len == start && !eof_flush {
            self.initialized = true;
            self.has_more = false;
            return ReadChunk { reset, entries: out };
        }
        let mut raw = Vec::new();
        let count = len.saturating_sub(start).min(MAX_INITIAL_LOG_BYTES);
        if file.seek(SeekFrom::Start(start)).is_err() || file.take(count).read_to_end(&mut raw).is_err() {
            return ReadChunk { reset, entries: out };
        }
        if !self.initialized && start > 0 {
            self.skip_line = true;
        }
        self.initialized = true;
        self.offset = start + raw.len() as u64;
        self.has_more = self.offset < len;
        let eof_flush = eof_flush && !self.has_more;

        let buf = if self.partial.is_empty() {
            raw
        } else {
            let mut partial = std::mem::take(&mut self.partial);
            partial.extend_from_slice(&raw);
            partial
        };
        let mut lines = buf.split(|&b| b == b'\n').peekable();
        let mut remainder = &[][..];
        while let Some(line) = lines.next() {
            let complete = lines.peek().is_some();
            if self.skip_line {
                self.skip_line = !complete;
            } else if line.len() > MAX_INITIAL_LOG_BYTES as usize {
                push_entry(&mut out, &mut self.last_kind, EntryKind::Plain, i18n::tr("… (ligne de journal trop volumineuse)").into());
                self.skip_line = !complete;
            } else if complete {
                self.decode_raw_line(line, &mut out);
            } else {
                remainder = line;
            }
        }
        if !remainder.is_empty() {
            if eof_flush {
                match self.mode {
                    DecoderMode::PlainText => self.decode_raw_line(remainder, &mut out),
                    _ => {
                        let text = String::from_utf8_lossy(remainder);
                        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(text.trim()) {
                            self.decode_json_obj(&obj, &mut out);
                        } else {
                            self.partial.extend_from_slice(remainder);
                        }
                    }
                }
            } else {
                self.partial.extend_from_slice(remainder);
            }
        }
        if eof_flush && self.mode == DecoderMode::AgyStream {
            self.flush_pending_response(&mut out);
        }
        if eof_flush && self.mode == DecoderMode::AgyTranscript && !self.agy_result_read {
            // Le transcript ne dit pas pourquoi agy s'est arrêté : seul `output.log` le sait.
            if let Some(result) = read_agy_result(&self.log_path) {
                self.agy_result_read = true;
                let reason = agy_failure_reason(&result);
                self.push_error_once(reason, &mut out);
            }
        }
        ReadChunk { reset, entries: out }
    }

    fn decode_raw_line(&mut self, bytes: &[u8], out: &mut Vec<LogEntry>) {
        let text = String::from_utf8_lossy(bytes);
        if self.mode == DecoderMode::PlainText {
            push_entry(out, &mut self.last_kind, EntryKind::Plain, clean_text_line(&text));
            return;
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) else {
            return;
        };
        self.decode_json_obj(&obj, out);
    }

    fn decode_json_obj(&mut self, obj: &Map<String, Value>, out: &mut Vec<LogEntry>) {
        match self.mode {
            DecoderMode::ClaudeCode => decode_claude_obj(obj, false, &mut self.seen_prompt, &mut self.last_kind, out),
            DecoderMode::ClaudeStream => decode_claude_obj(obj, true, &mut self.seen_prompt, &mut self.last_kind, out),
            DecoderMode::AgyTranscript => decode_agy_transcript_obj(obj, &mut self.last_kind, out),
            DecoderMode::AgyStream => self.decode_agy_stream_obj(obj, out),
            DecoderMode::CodexStream => self.decode_codex_obj(obj, out),
            DecoderMode::PlainText | DecoderMode::Undecided | DecoderMode::AgyPending { .. } => {}
        }
    }

    /// Erreur montrée une seule fois : `error` et `turn.failed` de Codex portent souvent le même
    /// message.
    fn push_error_once(&mut self, text: Option<String>, out: &mut Vec<LogEntry>) {
        let Some(text) = text else {
            return;
        };
        let same_in_view = out.last().is_some_and(|e| e.kind == EntryKind::Error && e.text == text);
        if same_in_view || (self.last_kind == Some(EntryKind::Error) && self.last_error.as_deref() == Some(text.as_str())) {
            return;
        }
        self.last_error = Some(text.clone());
        push_entry(out, &mut self.last_kind, EntryKind::Error, text);
    }

    /// Décode un événement de `codex exec --json`.
    fn decode_codex_obj(&mut self, obj: &Map<String, Value>, out: &mut Vec<LogEntry>) {
        let Some(event) = obj.get("type").and_then(Value::as_str) else {
            return;
        };
        match event {
            "error" => {
                let message = obj.get("message").and_then(Value::as_str);
                return self.push_error_once(message.and_then(format_tool_result_str), out);
            }
            "turn.failed" => {
                let message = obj.get("error").and_then(|e| e.get("message")).and_then(Value::as_str);
                return self.push_error_once(message.and_then(format_tool_result_str), out);
            }
            "item.started" | "item.updated" | "item.completed" => {}
            _ => return,
        }
        let Some(item) = obj.get("item").and_then(Value::as_object) else {
            return;
        };
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
        let completed = event == "item.completed";
        // Premier événement de cet élément ? Sans identifiant, seule la fin compte.
        let first_seen = match item.get("id").and_then(Value::as_str) {
            Some(id) => self.emitted_items.insert(id.to_string()),
            None => completed,
        };
        match item_type {
            "agent_message" | "reasoning" => {
                let text = item.get("text").and_then(Value::as_str).unwrap_or("");
                let cleaned = clean_markdown_text(text).trim().to_string();
                if completed && !cleaned.is_empty() {
                    let kind = if item_type == "reasoning" { EntryKind::Thinking } else { EntryKind::Text };
                    push_entry(out, &mut self.last_kind, kind, cleaned);
                }
            }
            "todo_list" => {
                // La fin du tour répète la dernière liste : inutile de la montrer deux fois.
                if first_seen || event == "item.updated" {
                    let tasks: Vec<(char, String)> = item
                        .get("items")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|task| {
                            let title = task.get("text").and_then(Value::as_str)?;
                            let done = task.get("completed").and_then(Value::as_bool).unwrap_or(false);
                            Some((if done { '✓' } else { '○' }, clean_summary(title, MAX_TOOL_SUMMARY_CHARS)))
                        })
                        .collect();
                    push_entry(out, &mut self.last_kind, EntryKind::Tool, format_task_list("todo_list", &tasks));
                }
            }
            "error" if item.get("severity").and_then(Value::as_str) == Some("warning") => {
                let message = item.get("message").and_then(Value::as_str);
                if let Some(text) = message.and_then(format_tool_result_str).filter(|_| completed) {
                    push_entry(out, &mut self.last_kind, EntryKind::Plain, text);
                }
            }
            "error" => {
                let message = item.get("message").and_then(Value::as_str);
                self.push_error_once(message.and_then(format_tool_result_str), out);
            }
            _ => {
                // La requête d'une recherche web n'est connue qu'à la fin.
                let show = if item_type == "web_search" { completed } else { first_seen };
                if show {
                    if let Some(text) = codex_tool_entry_text(item_type, item) {
                        push_entry(out, &mut self.last_kind, EntryKind::Tool, text);
                    }
                }
                if completed {
                    self.push_codex_outcome(item, out);
                }
            }
        }
    }

    /// Résultat d'un appel d'outil terminé de Codex : sortie, erreur, ou à défaut l'état d'échec.
    fn push_codex_outcome(&mut self, item: &Map<String, Value>, out: &mut Vec<LogEntry>) {
        let status = item.get("status").and_then(Value::as_str).unwrap_or("");
        let failed = matches!(status, "failed" | "declined")
            || item.get("exit_code").and_then(Value::as_i64).is_some_and(|code| code != 0);
        let output = item
            .get("aggregated_output")
            .and_then(Value::as_str)
            .and_then(format_tool_result_str)
            .or_else(|| extract_claude_tool_result(item.get("result").and_then(|r| r.get("content"))));
        if failed {
            let text = output
                .or_else(|| item.get("error").and_then(|e| e.get("message")).and_then(Value::as_str).and_then(format_tool_result_str))
                .or_else(|| format_tool_result_str(status));
            if let Some(t) = text {
                push_entry(out, &mut self.last_kind, EntryKind::Error, t);
            }
        } else if let Some(t) = output {
            push_entry(out, &mut self.last_kind, EntryKind::Result, t);
        }
    }

    fn decode_agy_stream_obj(&mut self, obj: &Map<String, Value>, out: &mut Vec<LogEntry>) {
        let Some(event) = obj.get("event").and_then(Value::as_str) else {
            return;
        };
        match event {
            "init" => {}
            "step_update" => {
                let Some(su) = obj.get("step_update").and_then(Value::as_object) else {
                    return;
                };
                let step_index = su.get("step_index").and_then(Value::as_i64);
                let state = su.get("state").and_then(Value::as_str).unwrap_or("");
                let step_type = su.get("step_type").and_then(Value::as_str).unwrap_or("");

                if let (Some((prev_idx, _)), Some(idx)) = (&self.pending_response, step_index) {
                    if *prev_idx != idx {
                        self.flush_pending_response(out);
                    }
                }

                match step_type {
                    "tool" => {
                        let tool_info = su.get("tool_info").and_then(Value::as_object);
                        let name = tool_info
                            .and_then(|ti| ti.get("name"))
                            .and_then(Value::as_str)
                            .or_else(|| su.get("tool_name").and_then(Value::as_str))
                            .unwrap_or("?");
                        let params = tool_info.and_then(|ti| ti.get("parameters"));
                        if state == "ACTIVE" {
                            let should_emit = match step_index {
                                Some(idx) => self.emitted_tool_steps.insert(idx),
                                None => true,
                            };
                            if should_emit {
                                let text = agy_tool_entry_text(name, params);
                                push_entry(out, &mut self.last_kind, EntryKind::Tool, text);
                            }
                        } else if !matches!(state, "" | "PENDING" | "QUEUED") {
                            let should_emit = match step_index {
                                Some(idx) => self.emitted_tool_steps.insert(idx),
                                None => true,
                            };
                            if should_emit {
                                let text = agy_tool_entry_text(name, params);
                                push_entry(out, &mut self.last_kind, EntryKind::Tool, text);
                            }
                            let is_error = state != "DONE";
                            let output = tool_info
                                .and_then(|ti| ti.get("output"))
                                .and_then(Value::as_str)
                                .and_then(format_tool_result_str);
                            let final_text = if is_error {
                                output
                                    .or_else(|| tool_info.and_then(|ti| ti.get("error")).and_then(Value::as_str).and_then(format_tool_result_str))
                                    .or_else(|| su.get("error").and_then(Value::as_str).and_then(format_tool_result_str))
                            } else {
                                output
                            };
                            if let Some(t) = final_text {
                                let kind = if is_error { EntryKind::Error } else { EntryKind::Result };
                                push_entry(out, &mut self.last_kind, kind, t);
                            }
                        }
                    }
                    "agent_response" => {
                        if let Some(delta) = su.get("text_delta").and_then(Value::as_str) {
                            if !delta.is_empty() {
                                let idx = step_index.unwrap_or(-1);
                                match &mut self.pending_response {
                                    Some((cur_idx, buf)) if *cur_idx == idx => buf.push_str(delta),
                                    _ => {
                                        self.flush_pending_response(out);
                                        self.pending_response = Some((idx, delta.to_string()));
                                    }
                                }
                            }
                        }
                        if state != "ACTIVE" {
                            self.flush_pending_response(out);
                        }
                    }
                    _ => {}
                }
            }
            "result" => {
                self.flush_pending_response(out);
                let Some(res) = obj.get("result").and_then(Value::as_object) else {
                    return;
                };
                let status = res.get("status").and_then(Value::as_str).unwrap_or("");
                let response = res.get("response").and_then(Value::as_str).unwrap_or("");
                if status != "SUCCESS" {
                    let text = agy_failure_reason(res)
                        .or_else(|| format_tool_result_str(response))
                        .or_else(|| format_tool_result_str(status));
                    self.push_error_once(text, out);
                } else if self.last_kind != Some(EntryKind::Text) {
                    let cleaned = clean_markdown_text(response);
                    if !cleaned.is_empty() {
                        push_entry(out, &mut self.last_kind, EntryKind::Text, cleaned);
                    }
                }
            }
            _ => {}
        }
    }
}

// ------------------------------------------------------------------ //
// Instructions pour les IA (§8)
// ------------------------------------------------------------------ //

/// Fichiers d'instructions utilisateur connus qui existent sur le poste.
pub fn existing_instruction_files(home: &Path) -> Vec<InstructionTarget> {
    let candidates = [
        ("Claude Code", home.join(".claude").join("CLAUDE.md")),
        ("Codex", home.join(".codex").join("AGENTS.md")),
        ("Gemini CLI", home.join(".gemini").join("GEMINI.md")),
        ("Antigravity CLI", home.join(".gemini").join("config").join("GEMINI.md")),
    ];
    candidates
        .into_iter()
        .filter(|(_, p)| p.is_file())
        .map(|(label, path)| InstructionTarget { label, path })
        .collect()
}

/// Ajoute ou remplace le bloc d'instructions entre marqueurs (écriture atomique, droits conservés).
pub fn upsert_instructions(path: &Path) -> std::io::Result<UpsertOutcome> {
    // Fichier géré par lien symbolique (dépôt de dotfiles) : on écrit dans sa cible, sinon le
    // renommage final remplacerait le lien par un fichier ordinaire.
    let resolved = if path.is_symlink() { path.canonicalize()? } else { path.to_path_buf() };
    let path = resolved.as_path();
    let (content, mode) = match fs::metadata(path) {
        Ok(meta) => (fs::read_to_string(path)?, Some(meta.permissions().mode() & 0o7777)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), None),
        Err(e) => return Err(e),
    };

    let (new_content, outcome) = if let Some(start) = content.find(INSTRUCTIONS_START) {
        let search_from = start + INSTRUCTIONS_START.len();
        if let Some(rel_end) = content[search_from..].find(INSTRUCTIONS_END) {
            let end_pos = search_from + rel_end + INSTRUCTIONS_END.len();
            let mut updated = String::with_capacity(content.len() + INSTRUCTIONS_TEXT.len());
            updated.push_str(&content[..start]);
            updated.push_str(INSTRUCTIONS_TEXT);
            updated.push_str(&content[end_pos..]);
            (updated, UpsertOutcome::Replaced)
        } else {
            (append_block(&content), UpsertOutcome::Appended)
        }
    } else {
        (append_block(&content), UpsertOutcome::Appended)
    };

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let fname = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "instructions".into());
    let tmp = parent.join(format!(".{fname}.sidetty-{}.tmp", std::process::id()));
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    if let Some(m) = mode {
        opts.mode(m);
    }
    let write = || -> std::io::Result<()> {
        let mut f = opts.open(&tmp)?;
        f.write_all(new_content.as_bytes())?;
        f.sync_all()?;
        drop(f);
        if let Some(m) = mode {
            fs::set_permissions(&tmp, fs::Permissions::from_mode(m))?;
        }
        fs::rename(&tmp, path)
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(outcome)
}

fn append_block(content: &str) -> String {
    if content.is_empty() {
        format!("{INSTRUCTIONS_TEXT}\n")
    } else if content.ends_with("\n\n") {
        format!("{content}{INSTRUCTIONS_TEXT}\n")
    } else if content.ends_with('\n') {
        format!("{content}\n{INSTRUCTIONS_TEXT}\n")
    } else {
        format!("{content}\n\n{INSTRUCTIONS_TEXT}\n")
    }
}

/// Dédoublonne une liste de chemins de projets en gardant l'ordre.
pub fn unique_projects(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in paths {
        if seen.insert(p.clone()) {
            out.push(p.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("sidetty-agents-{tag}-{}-{id}", std::process::id()));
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

    fn set_mtime(path: &Path, secs: i64) {
        let cpath = CString::new(path.to_string_lossy().as_bytes()).unwrap();
        let times = [
            libc::timespec { tv_sec: secs, tv_nsec: 0 },
            libc::timespec { tv_sec: secs, tv_nsec: 0 },
        ];
        let rc = unsafe { libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), times.as_ptr(), 0) };
        assert_eq!(rc, 0, "utimensat a échoué pour {}", path.display());
    }

    fn fixtures_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/agents")
    }

    #[test]
    fn agent_cmd_ignores_deleted_suffix_of_replaced_binary() {
        let tmp = TempDir::new("agent-cmd");
        let exe = tmp.0.join("sidetty-tui");
        fs::write(&exe, b"").unwrap();
        let shown = exe.display().to_string();

        // Binaire intact : chemin inchangé.
        assert_eq!(exe_for_agent_cmd(&exe), shown);
        // Binaire remplacé après le démarrage : on vise le nouveau, au même chemin.
        assert_eq!(exe_for_agent_cmd(Path::new(&format!("{shown} (deleted)"))), shown);
        // Binaire supprimé sans remplacement : repli sur le PATH.
        let gone = tmp.0.join("disparu");
        assert_eq!(exe_for_agent_cmd(Path::new(&format!("{} (deleted)", gone.display()))), "sidetty-tui");
    }

    fn copy_tree_templated(src: &Path, dst: &Path, root_str: &str, enc_proj: &str, alive_pid: u32, alive_start: u64) {
        fs::create_dir_all(dst).unwrap();
        for entry in fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap().replace("__PROJ__", enc_proj);
            let target = dst.join(name);
            if entry.file_type().unwrap().is_dir() {
                copy_tree_templated(&entry.path(), &target, root_str, enc_proj, alive_pid, alive_start);
            } else {
                let bytes = fs::read(entry.path()).unwrap();
                if let Ok(text) = std::str::from_utf8(&bytes) {
                    let replaced = text
                        .replace("{ROOT}", root_str)
                        .replace("{ALIVE_PID}", &alive_pid.to_string())
                        .replace("{ALIVE_PID_START}", &alive_start.to_string());
                    fs::write(&target, replaced).unwrap();
                } else {
                    fs::write(&target, bytes).unwrap();
                }
            }
        }
    }

    #[test]
    fn rfc3339_format_and_parse() {
        assert_eq!(format_rfc3339_utc(0), "1970-01-01T00:00:00Z");
        let ts = parse_rfc3339("2026-11-27T20:15:30Z").unwrap();
        assert_eq!(format_rfc3339_utc(ts), "2026-11-27T20:15:30Z");
        // Fraction de seconde et décalage horaire.
        assert_eq!(parse_rfc3339("2026-11-27T20:15:30.748Z"), Some(ts));
        assert_eq!(parse_rfc3339("2026-11-27T21:15:30+01:00"), Some(ts));
        assert_eq!(parse_rfc3339("2026-11-27T18:15:30.999-02:00"), Some(ts));
        // Année bissextile.
        let leap = parse_rfc3339("2024-02-29T12:00:00Z").unwrap();
        assert_eq!(format_rfc3339_utc(leap), "2024-02-29T12:00:00Z");
        assert!(parse_rfc3339("2025-02-29T12:00:00Z").is_none());
        assert!(parse_rfc3339("pas-une-date").is_none());
    }

    #[test]
    fn generate_agent_id_format() {
        let ts = parse_rfc3339("2026-11-27T20:15:30Z").unwrap();
        let id = generate_agent_id(ts);
        assert!(id.starts_with("20261127T201530Z-"), "id={id}");
        let suffix = &id["20261127T201530Z-".len()..];
        assert_eq!(suffix.len(), 6);
        assert!(suffix.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    }

    #[test]
    fn parse_proc_stat_with_spaces_and_parens() {
        let stat = "12345 (mon ) (prog test) S 1 12345 12345 0 -1 4194304 100 0 0 0 1 2 0 0 20 0 1 0 98765432 1000 50";
        assert_eq!(parse_proc_stat(stat), Some(('S', 98_765_432)));
        let pid = std::process::id();
        let start = read_pid_start(pid).expect("pid_start du processus courant");
        assert!(is_pid_alive(pid, Some(start)));
        assert!(!is_pid_alive(pid, Some(start + 1)));
    }

    fn serialize_entries(entries: &[LogEntry]) -> Vec<String> {
        let mut out = Vec::new();
        for e in entries {
            let mut lines = e.text.split('\n');
            if let Some(first) = lines.next() {
                out.push(format!("{}|{first}", e.kind.tag()));
            }
            for rest in lines {
                out.push(format!("+|{rest}"));
            }
        }
        out
    }

    fn make_test_agent(source: AgentSource, log_path: PathBuf, command: Vec<String>) -> Agent {
        Agent {
            key: "test:1".into(),
            id: "test-1".into(),
            source,
            name: "Test".into(),
            tool: "test".into(),
            agent_type: None,
            model: None,
            project: PathBuf::from("/p"),
            cwd: None,
            command,
            state: AgentState::Running,
            started_at: 1_800_000_000,
            ended_at: None,
            last_activity: 1_800_000_000,
            exit_code: None,
            log_path,
            log_format: LogFormat::Text,
            pid: None,
            pid_start: None,
        }
    }

    #[test]
    fn shared_fixtures_discovery_states_and_rendering() {
        i18n::with_lang(i18n::Lang::Fr, || {
            let tmp = TempDir::new("fixtures");
            let root = tmp.0.canonicalize().unwrap();
            let proj = root.join("proj");
            let proj_sub = proj.join("sub");
            let proj_other = root.join("proj-other");
            fs::create_dir_all(&proj_sub).unwrap();
            fs::create_dir_all(&proj_other).unwrap();

            let my_pid = std::process::id();
            let my_start = read_pid_start(my_pid).unwrap();
            let enc = encode_claude_path(&proj);
            let claude_dst = root.join("claude");
            let generic_dst = root.join("generic");
            copy_tree_templated(&fixtures_root().join("claude"), &claude_dst, &root.to_string_lossy(), &enc, my_pid, my_start);
            copy_tree_templated(&fixtures_root().join("generic"), &generic_dst, &root.to_string_lossy(), &enc, my_pid, my_start);

            let now = parse_rfc3339("2026-11-27T20:05:00Z").unwrap();
            let subagents = claude_dst.join("projects").join(&enc).join("sess-1").join("subagents");
            // Fixe les mtimes pour un résultat déterministe.
            set_mtime(&subagents.join("agent-running.meta.json"), now - 30);
            set_mtime(&subagents.join("agent-running.jsonl"), now - 10);
            set_mtime(&subagents.join("agent-finished.meta.json"), now - 60);
            set_mtime(&subagents.join("agent-finished.jsonl"), now - 60);
            set_mtime(&subagents.join("agent-stopped.meta.json"), now - 120);
            set_mtime(&subagents.join("agent-stopped.jsonl"), now - 120);
            set_mtime(&subagents.join("agent-stale.meta.json"), now - 1200);
            set_mtime(&subagents.join("agent-stale.jsonl"), now - 1200);
            set_mtime(&subagents, now - 10);
            set_mtime(&claude_dst.join("projects").join(format!("{enc}-other")).join("sess-2").join("subagents"), now - 10);

            // Découverte Claude Code : le piège `proj-other` est exclu.
            let claude = scan_claude_agents(&claude_dst, std::slice::from_ref(&proj), now);
            assert_eq!(claude.len(), 4, "agents Claude trouvés : {claude:?}");
            let by_id: HashMap<&str, &Agent> = claude.iter().map(|a| (a.id.as_str(), a)).collect();
            assert_eq!(by_id["running"].state, AgentState::Running);
            assert_eq!(by_id["finished"].state, AgentState::Succeeded);
            assert_eq!(by_id["stopped"].state, AgentState::Cancelled);
            assert_eq!(by_id["stale"].state, AgentState::Stale);
            assert!(!by_id.contains_key("outside"));

            // Projets imbriqués : le plus profond (`proj/sub`) l'emporte pour `finished`.
            let nested = scan_claude_agents(&claude_dst, &[proj.clone(), proj_sub.clone()], now);
            let fin = nested.iter().find(|a| a.id == "finished").unwrap();
            assert_eq!(fin.project, proj_sub);

            // Découverte générique : protocole 2, JSON cassé et `log` malveillants ignorés.
            // Balayage limité au projet actif : le rattachement tient compte des autres projets
            // ouverts (l'agent du sous-projet ne remonte pas dans le projet parent).
            let scoped = scan_claude_agents_in(&claude_dst, std::slice::from_ref(&proj), &[proj.clone(), proj_sub.clone()], now);
            let nested_full = scan_claude_agents(&claude_dst, &[proj.clone(), proj_sub.clone()], now);
            let mut in_proj: Vec<&str> = nested_full.iter().filter(|a| a.project == proj).map(|a| a.id.as_str()).collect();
            let mut scoped_ids: Vec<&str> = scoped.iter().map(|a| a.id.as_str()).collect();
            in_proj.sort_unstable();
            scoped_ids.sort_unstable();
            assert_eq!(scoped_ids, in_proj);
            assert!(scoped.iter().all(|a| a.project == proj));

            let generic = scan_generic_agents(&generic_dst, std::slice::from_ref(&proj), now);
            assert_eq!(generic.len(), 5, "agents génériques trouvés : {generic:?}");
            let g_by_id: HashMap<&str, &Agent> = generic.iter().map(|a| (a.id.as_str(), a)).collect();
            assert_eq!(g_by_id["20261127T200000Z-a1b2c3"].state, AgentState::Running);
            assert_eq!(g_by_id["20261127T195500Z-b2c3d4"].state, AgentState::Succeeded);
            assert_eq!(g_by_id["20261127T195000Z-c3d4e5"].state, AgentState::Failed);
            assert_eq!(g_by_id["20261127T194500Z-d4e5f6"].state, AgentState::Cancelled);
            assert_eq!(g_by_id["20261127T194000Z-e5f601"].state, AgentState::Interrupted);

            // Rendu identique aux fichiers expected/*.txt partagés.
            let empty_brain = root.join("empty-brain");
            fs::create_dir_all(&empty_brain).unwrap();
            let check_expected = |agent: &Agent, eof_flush: bool, expected_path: PathBuf| {
                let mut tailer = LogTailer::with_brain_dir(agent, empty_brain.clone());
                let chunk = tailer.read_next(eof_flush);
                assert!(!chunk.reset);
                let got = serialize_entries(&chunk.entries);
                let exp_raw = fs::read_to_string(&expected_path).unwrap();
                let exp: Vec<String> = exp_raw.lines().map(String::from).collect();
                assert_eq!(got, exp, "rendu différent pour {}", expected_path.display());
            };
            check_expected(by_id["running"], false, fixtures_root().join("expected/claude-running.txt"));
            check_expected(by_id["finished"], true, fixtures_root().join("expected/claude-finished.txt"));
            check_expected(g_by_id["20261127T200000Z-a1b2c3"], false, fixtures_root().join("expected/generic-running.txt"));

            // Nouveaux cas de conversation (lus via le vrai chemin `scan_generic_agents` sur agent.json).
            let conv_dst = root.join("conversations");
            copy_tree_templated(&fixtures_root().join("conversations"), &conv_dst, &root.to_string_lossy(), &enc, my_pid, my_start);
            let conv_agents = scan_generic_agents(&conv_dst, std::slice::from_ref(&proj), now);
            let c_by_id: HashMap<&str, &Agent> = conv_agents.iter().map(|a| (a.id.as_str(), a)).collect();

            // claude -p stream-json
            let cs_agent = c_by_id["20261127T201500Z-c1a0d0"];
            let mut cs_tailer = LogTailer::with_brain_dir(cs_agent, empty_brain.clone());
            let cs_chunk = cs_tailer.read_next(true);
            assert_eq!(cs_tailer.detected_model.as_deref(), Some("claude-example-model"));
            let cs_exp: Vec<String> = fs::read_to_string(fixtures_root().join("conversations/expected/claude-stream.txt"))
                .unwrap()
                .lines()
                .map(String::from)
                .collect();
            assert_eq!(serialize_entries(&cs_chunk.entries), cs_exp);

            // agy stream-json (sans transcript : repli sur le flux)
            let as_agent = c_by_id["20261127T202000Z-a9e0a1"];
            let mut as_tailer = LogTailer::with_brain_dir(as_agent, empty_brain.clone());
            let as_chunk = as_tailer.read_next(true);
            assert_eq!(as_tailer.detected_model.as_deref(), Some("example-gemini-model"));
            let as_exp: Vec<String> = fs::read_to_string(fixtures_root().join("conversations/expected/agy-stream.txt"))
                .unwrap()
                .lines()
                .map(String::from)
                .collect();
            assert_eq!(serialize_entries(&as_chunk.entries), as_exp);

            // Flux précédés d'avertissements : `codex exec --json`, et agy avec une option refusée.
            for (id, name, model) in [
                ("20261127T204000Z-c0dec0", "codex-stream", None),
                ("20261127T204500Z-a9e0a2", "agy-warning", Some("example-gemini-model")),
            ] {
                let mut tailer = LogTailer::with_brain_dir(c_by_id[id], empty_brain.clone());
                let chunk = tailer.read_next(true);
                assert!(!chunk.reset);
                assert_eq!(tailer.detected_model.as_deref(), model);
                let exp = fs::read_to_string(fixtures_root().join(format!("conversations/expected/{name}.txt"))).unwrap();
                assert_eq!(serialize_entries(&chunk.entries), exp.lines().collect::<Vec<_>>(), "rendu différent pour {name}");
            }

            // agy transcript_full.jsonl (le flux de output.log et la consigne de commande sont ignorés)
            let at_agent = c_by_id["20261127T203000Z-b20b20"];
            let brain_dst = conv_dst.join("agy-brain");
            let mut at_tailer = LogTailer::with_brain_dir(at_agent, brain_dst);
            let at_chunk = at_tailer.read_next(true);
            assert_eq!(at_tailer.detected_model.as_deref(), Some("example-gemini-model"));
            let at_exp: Vec<String> = fs::read_to_string(fixtures_root().join("conversations/expected/agy-transcript.txt"))
                .unwrap()
                .lines()
                .map(String::from)
                .collect();
            assert_eq!(serialize_entries(&at_chunk.entries), at_exp);
        });
    }

    #[test]
    fn log_backlog_and_oversized_partial_line() {
        let tmp = TempDir::new("tail-backlog");
        let log = tmp.0.join("output.log");
        fs::write(&log, "ready\n").unwrap();
        let agent = make_test_agent(AgentSource::Generic, log.clone(), Vec::new());
        let mut tailer = LogTailer::with_brain_dir(&agent, tmp.0.clone());
        tailer.read_next(false);
        let mut file = OpenOptions::new().append(true).open(log).unwrap();
        file.write_all(&vec![b'x'; 2 * MAX_INITIAL_LOG_BYTES as usize + 1]).unwrap();
        file.write_all(b"\nnext").unwrap();
        assert!(tailer.read_next(true).entries.is_empty());
        assert!(tailer.has_more);
        assert_eq!(tailer.read_next(true).entries.len(), 1);
        assert!(tailer.partial.is_empty());
        let last = tailer.read_next(true);
        assert_eq!(last.entries.len(), 1);
        assert_eq!(last.entries[0].text, "next");
        assert!(!tailer.has_more);
    }

    #[test]
    fn incremental_tailer_handles_partial_json_and_appends() {
        i18n::with_lang(i18n::Lang::Fr, || {
            let tmp = TempDir::new("tail");
            let log = tmp.0.join("agent.jsonl");
            fs::write(&log, "{\"type\":\"user\",\"message\":{\"content\":\"Salut\"}}\n{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"part").unwrap();
            let agent = make_test_agent(AgentSource::ClaudeCode, log.clone(), Vec::new());
            let mut tailer = LogTailer::with_brain_dir(&agent, tmp.0.join("brain"));
            let first = tailer.read_next(false);
            assert!(!first.reset);
            assert_eq!(first.entries.len(), 1);
            assert_eq!(first.entries[0].kind, EntryKind::Prompt);
            assert_eq!(first.entries[0].text, "Salut");
            assert!(!tailer.partial.is_empty());

            let mut f = OpenOptions::new().append(true).open(&log).unwrap();
            f.write_all(b"ie 2\"}]}}\n").unwrap();
            drop(f);
            let second = tailer.read_next(false);
            assert!(!second.reset);
            assert_eq!(second.entries.len(), 1);
            assert_eq!(second.entries[0].kind, EntryKind::Text);
            assert_eq!(second.entries[0].text, "partie 2");
            assert!(tailer.partial.is_empty());
        });
    }

    #[test]
    fn prompt_from_command_selection_rules() {
        // Élément le plus long avec espacement ne commençant pas par `-`.
        assert_eq!(
            prompt_from_command(&[
                "claude".into(),
                "-p".into(),
                "court ici".into(),
                "--long-flag avec espace".into(),
                "Une consigne nettement plus longue".into(),
            ]),
            Some("Une consigne nettement plus longue".into())
        );
        // Aucun élément convenable (pas d'espace, ou seulement command[0] ou drapeaux).
        assert_eq!(prompt_from_command(&["un programme".into(), "exec".into(), "relire".into(), "-x a b".into()]), None);
        assert_eq!(prompt_from_command(&[]), None);
        // Égalité de longueur : le premier gagne.
        assert_eq!(
            prompt_from_command(&["tool".into(), "un deux".into(), "ab cdef".into()]),
            Some("un deux".into())
        );
    }

    #[test]
    fn claude_stream_result_error_and_fallback_text() {
        i18n::with_lang(i18n::Lang::Fr, || {
            let tmp = TempDir::new("cs-res");
            let log1 = tmp.0.join("err.log");
            fs::write(
                &log1,
                "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"claude-example-model\"}\n\
                 {\"type\":\"result\",\"subtype\":\"error_max_turns\",\"is_error\":true,\"result\":\"Limite atteinte\"}\n",
            )
            .unwrap();
            let a1 = make_test_agent(AgentSource::Generic, log1, Vec::new());
            let mut t1 = LogTailer::with_brain_dir(&a1, tmp.0.join("brain"));
            let c1 = t1.read_next(true);
            assert_eq!(c1.entries, vec![LogEntry { kind: EntryKind::Error, text: "Limite atteinte".into() }]);

            // Sans texte `result`, repli sur `subtype`.
            let log2 = tmp.0.join("err2.log");
            fs::write(
                &log2,
                "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"claude-example-model\"}\n\
                 {\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":false}\n",
            )
            .unwrap();
            let a2 = make_test_agent(AgentSource::Generic, log2, Vec::new());
            let mut t2 = LogTailer::with_brain_dir(&a2, tmp.0.join("brain"));
            let c2 = t2.read_next(true);
            assert_eq!(c2.entries, vec![LogEntry { kind: EntryKind::Error, text: "error_during_execution".into() }]);

            // `result` succès émis comme `text` quand la dernière entrée n'est pas `text`.
            let log3 = tmp.0.join("ok.log");
            fs::write(
                &log3,
                "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"claude-example-model\"}\n\
                 {\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"name\":\"Read\",\"input\":{\"file_path\":\"a.rs\"}}]}}\n\
                 {\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"Tout est bon.\"}\n",
            )
            .unwrap();
            let a3 = make_test_agent(AgentSource::Generic, log3, Vec::new());
            let mut t3 = LogTailer::with_brain_dir(&a3, tmp.0.join("brain"));
            let c3 = t3.read_next(true);
            assert_eq!(
                c3.entries,
                vec![
                    LogEntry { kind: EntryKind::Tool, text: "Read a.rs".into() },
                    LogEntry { kind: EntryKind::Text, text: "Tout est bon.".into() },
                ]
            );
        });
    }

    #[test]
    fn agy_stream_deltas_step_switch_and_tool_error() {
        i18n::with_lang(i18n::Lang::Fr, || {
            let tmp = TempDir::new("agy-st");
            let log = tmp.0.join("output.log");
            // Première passe : init + début d'une ligne text_delta coupée.
            fs::write(
                &log,
                "{\"event\":\"init\",\"conversation_id\":\"bad/id\",\"init\":{\"model\":\"example-gemini-model\"}}\n\
                 {\"event\":\"step_update\",\"step_update\":{\"step_index\":1,\"state\":\"ACTIVE\",\"step_type\":\"agent_response\",\"text_delta\":\"Bon",
            )
            .unwrap();
            let agent = make_test_agent(AgentSource::Generic, log.clone(), Vec::new());
            let mut tailer = LogTailer::with_brain_dir(&agent, tmp.0.join("brain"));
            let c1 = tailer.read_next(false);
            assert!(c1.entries.is_empty());
            assert_eq!(tailer.detected_model.as_deref(), Some("example-gemini-model"));

            // Deuxième passe : fin de la ligne + 2e delta + événement d'un autre step_index (vide l'accumulation) + outil en erreur.
            let mut f = OpenOptions::new().append(true).open(&log).unwrap();
            f.write_all(
                b"jour \"}}\n\
                 {\"event\":\"step_update\",\"step_update\":{\"step_index\":1,\"state\":\"ACTIVE\",\"step_type\":\"agent_response\",\"text_delta\":\"monde\"}}\n\
                 {\"event\":\"step_update\",\"step_update\":{\"step_index\":2,\"state\":\"ERROR\",\"step_type\":\"tool\",\"tool_info\":{\"name\":\"run_command\",\"parameters\":{\"CommandLine\":\"false\"},\"output\":\"echec\"}}}\n",
            )
            .unwrap();
            drop(f);
            let c2 = tailer.read_next(false);
            assert_eq!(
                c2.entries,
                vec![
                    LogEntry { kind: EntryKind::Text, text: "Bonjour monde".into() },
                    LogEntry { kind: EntryKind::Tool, text: "run_command false".into() },
                    LogEntry { kind: EntryKind::Error, text: "echec".into() },
                ]
            );
        });
    }

    #[test]
    fn agy_transcript_fallback_wait_and_security() {
        i18n::with_lang(i18n::Lang::Fr, || {
            let tmp = TempDir::new("agy-tr");
            let brain = tmp.0.join("brain");
            fs::create_dir_all(&brain).unwrap();

            // 1. Repli sur transcript.jsonl quand transcript_full.jsonl est absent.
            let conv = "00000000-0000-4000-8000-0000000000c9";
            let logs_dir = brain.join(conv).join(".system_generated").join("logs");
            fs::create_dir_all(&logs_dir).unwrap();
            fs::write(
                logs_dir.join("transcript.jsonl"),
                "{\"step_index\":0,\"type\":\"USER_INPUT\",\"content\":\"Consigne courte\"}\n",
            )
            .unwrap();
            let log1 = tmp.0.join("o1.log");
            fs::write(&log1, format!("{{\"event\":\"init\",\"conversation_id\":\"{conv}\"}}\n")).unwrap();
            let a1 = make_test_agent(AgentSource::Generic, log1, vec!["agy".into(), "ignorée ici".into()]);
            let mut t1 = LogTailer::with_brain_dir(&a1, brain.clone());
            let c1 = t1.read_next(false);
            assert_eq!(c1.entries, vec![LogEntry { kind: EntryKind::Prompt, text: "Consigne courte".into() }]);

            // 2. Sans transcript, agent actif : rien au 1er passage ; après 10 s ou avec eof_flush : mode flux.
            let log2 = tmp.0.join("o2.log");
            fs::write(
                &log2,
                "{\"event\":\"init\",\"conversation_id\":\"00000000-0000-4000-8000-0000000000d0\"}\n\
                 {\"event\":\"result\",\"result\":{\"status\":\"SUCCESS\",\"response\":\"Depuis flux\"}}\n",
            )
            .unwrap();
            let a2 = make_test_agent(AgentSource::Generic, log2.clone(), vec!["agy".into(), "Ma consigne".into()]);
            let t0 = Instant::now();
            let mut t2 = LogTailer::with_brain_dir(&a2, brain.clone());
            assert!(t2.read_next_at(false, t0).entries.is_empty());
            assert!(t2.read_next_at(false, t0 + Duration::from_secs(5)).entries.is_empty());
            let c2 = t2.read_next_at(false, t0 + Duration::from_secs(11));
            assert_eq!(
                c2.entries,
                vec![
                    LogEntry { kind: EntryKind::Prompt, text: "Ma consigne".into() },
                    LogEntry { kind: EntryKind::Text, text: "Depuis flux".into() },
                ]
            );
            // Avec eof_flush : bascule immédiate en mode flux.
            let mut t2b = LogTailer::with_brain_dir(&a2, brain.clone());
            let c2b = t2b.read_next_at(true, t0);
            assert_eq!(c2b.entries, c2.entries);

            // 3. conversation_id invalide (`../x`) : mode flux sans jamais lire hors du dossier brain.
            let outside_logs = tmp.0.join("x").join(".system_generated").join("logs");
            fs::create_dir_all(&outside_logs).unwrap();
            fs::write(
                outside_logs.join("transcript_full.jsonl"),
                "{\"step_index\":0,\"type\":\"USER_INPUT\",\"content\":\"SECRET\"}\n",
            )
            .unwrap();
            let log3 = tmp.0.join("o3.log");
            fs::write(
                &log3,
                "{\"event\":\"init\",\"conversation_id\":\"../x\"}\n\
                 {\"event\":\"result\",\"result\":{\"status\":\"SUCCESS\",\"response\":\"OK flux\"}}\n",
            )
            .unwrap();
            let a3 = make_test_agent(AgentSource::Generic, log3, Vec::new());
            let mut t3 = LogTailer::with_brain_dir(&a3, brain.clone());
            let c3 = t3.read_next(false);
            assert_eq!(c3.entries, vec![LogEntry { kind: EntryKind::Text, text: "OK flux".into() }]);

            // 4. Lien symbolique sortant du dossier brain : refusé.
            let secret = tmp.0.join("secret.jsonl");
            fs::write(&secret, "{\"step_index\":0,\"type\":\"USER_INPUT\",\"content\":\"INTERDIT\"}\n").unwrap();
            let conv_link = "00000000-0000-4000-8000-0000000000e1";
            let link_dir = brain.join(conv_link).join(".system_generated").join("logs");
            fs::create_dir_all(&link_dir).unwrap();
            std::os::unix::fs::symlink(&secret, link_dir.join("transcript_full.jsonl")).unwrap();
            assert!(find_agy_transcript(&brain, conv_link).is_none());
        });
    }

    #[test]
    fn stream_starting_after_plain_lines_restarts_the_view() {
        let tmp = TempDir::new("late-start");
        let log = tmp.0.join("output.log");
        let append = |text: &str| {
            OpenOptions::new().create(true).append(true).open(&log).unwrap().write_all(text.as_bytes()).unwrap();
        };
        append("warning: option ignorée\n");
        let agent = make_test_agent(AgentSource::Generic, log.clone(), vec!["codex".into(), "Ma consigne".into()]);
        let mut tailer = LogTailer::with_brain_dir(&agent, tmp.0.join("brain"));
        // Tant qu'aucun flux n'a commencé, le texte s'affiche tel quel, sans attendre.
        let c1 = tailer.read_next(false);
        assert!(!c1.reset);
        assert_eq!(serialize_entries(&c1.entries), ["prompt|Ma consigne", "plain|warning: option ignorée"]);
        assert!(tailer.read_next(false).entries.is_empty());

        // Le flux commence : la vue repart de zéro, décodée, puis continue normalement.
        append("{\"type\":\"thread.started\",\"thread_id\":\"t\"}\n{\"type\":\"item.completed\",\"item\":{\"id\":\"i0\",\"type\":\"agent_message\",\"text\":\"Bonjour\"}}\n");
        let c2 = tailer.read_next(false);
        assert!(c2.reset);
        assert_eq!(serialize_entries(&c2.entries), ["prompt|Ma consigne", "text|Bonjour"]);
        append("{\"type\":\"item.completed\",\"item\":{\"id\":\"i1\",\"type\":\"agent_message\",\"text\":\"Fin\"}}\n");
        let c3 = tailer.read_next(true);
        assert!(!c3.reset);
        assert_eq!(serialize_entries(&c3.entries), ["text|Fin"]);

        // Au-delà des premières lignes, un journal de texte reste du texte.
        let long = tmp.0.join("long.log");
        let start = "{\"type\":\"thread.started\",\"thread_id\":\"t\"}";
        fs::write(&long, format!("{}{start}\n", "ligne\n".repeat(MAX_DETECT_LINES))).unwrap();
        let agent = make_test_agent(AgentSource::Generic, long, Vec::new());
        let c4 = LogTailer::with_brain_dir(&agent, tmp.0.join("brain")).read_next(true);
        assert_eq!(c4.entries.len(), MAX_DETECT_LINES + 1);
        assert!(c4.entries.iter().all(|e| e.kind == EntryKind::Plain));
    }

    #[test]
    fn agy_failure_reason_is_shown_with_and_without_transcript() {
        let tmp = TempDir::new("agy-fail");
        let conv = "00000000-0000-4000-8000-0000000000f1";
        let log = tmp.0.join("output.log");
        fs::write(
            &log,
            format!(
                "{{\"event\":\"init\",\"conversation_id\":\"{conv}\"}}\n\
                 error: Crédits épuisés.\n\
                 {{\"event\":\"result\",\"result\":{{\"status\":\"ERROR\",\"response\":\"Je lis.\",\"error\":\"Crédits épuisés.\"}}}}\n\
                 AGY_ERROR: {{\"error_code\":429}}\n"
            ),
        )
        .unwrap();
        let agent = make_test_agent(AgentSource::Generic, log, vec!["agy".into(), "Ma consigne".into()]);

        // Sans transcript : la raison, pas toute la réponse.
        let brain = tmp.0.join("brain");
        let c1 = LogTailer::with_brain_dir(&agent, brain.clone()).read_next(true);
        assert_eq!(serialize_entries(&c1.entries), ["prompt|Ma consigne", "error|Crédits épuisés."]);

        // Avec transcript : rien tant que l'agent travaille, puis la raison une seule fois.
        let logs_dir = brain.join(conv).join(".system_generated").join("logs");
        fs::create_dir_all(&logs_dir).unwrap();
        fs::write(logs_dir.join("transcript.jsonl"), "{\"type\":\"USER_INPUT\",\"content\":\"Ma consigne\"}\n").unwrap();
        let mut tailer = LogTailer::with_brain_dir(&agent, brain);
        assert_eq!(serialize_entries(&tailer.read_next(false).entries), ["prompt|Ma consigne"]);
        assert_eq!(serialize_entries(&tailer.read_next(true).entries), ["error|Crédits épuisés."]);
        assert!(tailer.read_next(true).entries.is_empty());
    }

    #[test]
    fn instruction_files_include_the_agy_global_rules() {
        let tmp = TempDir::new("instr-files");
        fs::create_dir_all(tmp.0.join(".gemini/config")).unwrap();
        assert!(existing_instruction_files(&tmp.0).is_empty());
        fs::write(tmp.0.join(".gemini/config/GEMINI.md"), "# Règles\n").unwrap();
        let found = existing_instruction_files(&tmp.0);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].label, "Antigravity CLI");
    }

    #[test]
    fn tailer_resets_when_log_shrinks() {
        let tmp = TempDir::new("reset");
        let log = tmp.0.join("output.log");
        fs::write(&log, "première ligne assez longue\ndeuxième ligne assez longue\n").unwrap();
        let agent = make_test_agent(AgentSource::Generic, log.clone(), Vec::new());
        let mut tailer = LogTailer::with_brain_dir(&agent, tmp.0.join("brain"));
        let c1 = tailer.read_next(false);
        assert!(!c1.reset);
        assert_eq!(c1.entries.len(), 2);

        // Réécriture plus courte : reset == true et nouvelles entrées.
        fs::write(&log, "court\n").unwrap();
        let c2 = tailer.read_next(false);
        assert!(c2.reset);
        assert_eq!(c2.entries, vec![LogEntry { kind: EntryKind::Plain, text: "court".into() }]);
    }

    #[test]
    fn task_lists_agy_summaries_and_pruning() {
        i18n::with_lang(i18n::Lang::Fr, || {
            // Liste de tâches > 30 : borne à 30 + ligne « … (N tâches de plus) ».
            let steps: Vec<Value> = (0..32)
                .map(|i| {
                    let st = match i % 3 {
                        0 => "done",
                        1 => "in_progress",
                        _ => "pending",
                    };
                    serde_json::json!({"title": format!("Tâche  \n\t{i}"), "status": st})
                })
                .collect();
            let text = agy_tool_entry_text("update_steps", Some(&serde_json::json!({"steps": steps})));
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines.len(), 32); // nom + 30 tâches + overflow
            assert_eq!(lines[0], "update_steps");
            assert_eq!(lines[1], "✓ Tâche 0");
            assert_eq!(lines[2], "▸ Tâche 1");
            assert_eq!(lines[3], "○ Tâche 2");
            assert_eq!(lines[31], "… (2 tâches de plus)");

            // Résumé agy : ordre des clés, repli toolSummary, JSON filtré, `{}` vide.
            assert_eq!(
                agy_tool_entry_text(
                    "run",
                    Some(&serde_json::json!({"Path": "a.rs", "CommandLine": "cargo\n  test", "toolSummary": "x"}))
                ),
                "run cargo test"
            );
            assert_eq!(
                agy_tool_entry_text("custom", Some(&serde_json::json!({"toolSummary": "Résumé   ici", "other": 1}))),
                "custom Résumé ici"
            );
            assert_eq!(
                agy_tool_entry_text(
                    "custom",
                    Some(&serde_json::json!({"b": 2, "a": 1, "toolAction": "x", "WaitMsBeforeAsync": 5000}))
                ),
                "custom {\"a\":1,\"b\":2}"
            );
            assert_eq!(
                agy_tool_entry_text("custom", Some(&serde_json::json!({"toolAction": "x", "WaitMsBeforeAsync": 100}))),
                "custom"
            );

            // Élagage 5 000 → 4 000 (hystérésis).
            let mut entries: Vec<LogEntry> = (0..5_000)
                .map(|i| LogEntry { kind: EntryKind::Plain, text: format!("L{i}") })
                .collect();
            assert_eq!(prune_entries(&mut entries), 0);
            assert_eq!(entries.len(), 5_000);
            entries.push(LogEntry { kind: EntryKind::Plain, text: "L5000".into() });
            assert_eq!(prune_entries(&mut entries), 1_001);
            assert_eq!(entries.len(), 4_000);
            assert_eq!(entries[0].text, "L1001");
            assert_eq!(entries.last().unwrap().text, "L5000");
        });
    }

    #[test]
    fn panel_visibility_grace_window_sorting_and_badge() {
        let now = 1_800_000_000i64;
        let mk = |id: &str, state: AgentState, started: i64, ended: Option<i64>| Agent {
            key: format!("generic:{id}"),
            id: id.into(),
            source: AgentSource::Generic,
            name: id.into(),
            tool: "codex".into(),
            agent_type: None,
            model: None,
            project: PathBuf::from("/p"),
            cwd: None,
            command: Vec::new(),
            state,
            started_at: started,
            ended_at: ended,
            last_activity: ended.unwrap_or(started),
            exit_code: None,
            log_path: PathBuf::from("/p/out.log"),
            log_format: LogFormat::Text,
            pid: None,
            pid_start: None,
        };
        let list = vec![
            mk("old-done", AgentState::Succeeded, now - 1000, Some(now - 700)),
            mk("recent-done", AgentState::Succeeded, now - 200, Some(now - 60)),
            mk("active-1", AgentState::Running, now - 100, None),
            mk("active-2", AgentState::Running, now - 50, None),
        ];
        assert_eq!(active_count(&list), 2);
        let vis = panel_agents(&list, Some(now), now);
        let ids: Vec<&str> = vis.iter().map(|a| a.id.as_str()).collect();
        // Actifs d'abord (plus récent d'abord), puis terminés < 10 min ; old-done (> 10 min) exclu.
        assert_eq!(ids, vec!["active-2", "active-1", "recent-done"]);

        // Aucun actif : visible pendant 30 s de grâce, caché après.
        let done_only = vec![mk("just-done", AgentState::Succeeded, now - 40, Some(now - 5))];
        assert_eq!(panel_agents(&done_only, Some(now - 10), now).len(), 1);
        assert!(panel_agents(&done_only, Some(now - 30), now).is_empty());
        assert!(panel_agents(&done_only, None, now).is_empty());
    }

    #[test]
    fn cleanup_deletes_old_finished_but_keeps_alive() {
        let tmp = TempDir::new("cleanup");
        let now = parse_rfc3339("2026-11-27T20:00:00Z").unwrap();
        let my_pid = std::process::id();
        let my_start = read_pid_start(my_pid).unwrap();

        let old_done = tmp.0.join("20261101T100000Z-0a0b0c");
        fs::create_dir_all(&old_done).unwrap();
        fs::write(
            old_done.join("agent.json"),
            r#"{"protocol":1,"id":"old-done","name":"Ancien","project":"/p","started_at":"2026-11-01T10:00:00Z","state":"succeeded","ended_at":"2026-11-01T10:05:00Z","log":"output.log"}"#,
        )
        .unwrap();

        let recent_done = tmp.0.join("20261126T100000Z-0a0b0d");
        fs::create_dir_all(&recent_done).unwrap();
        fs::write(
            recent_done.join("agent.json"),
            r#"{"protocol":1,"id":"recent-done","name":"Récent","project":"/p","started_at":"2026-11-26T10:00:00Z","state":"succeeded","ended_at":"2026-11-26T10:05:00Z","log":"output.log"}"#,
        )
        .unwrap();

        let old_alive = tmp.0.join("20261101T100000Z-0a0b0e");
        fs::create_dir_all(&old_alive).unwrap();
        fs::write(
            old_alive.join("agent.json"),
            format!(
                r#"{{"protocol":1,"id":"old-alive","name":"Vivant","project":"/p","started_at":"2026-11-01T10:00:00Z","state":"running","pid":{my_pid},"pid_start":{my_start},"log":"output.log"}}"#
            ),
        )
        .unwrap();
        set_mtime(&old_alive.join("agent.json"), now - 20 * 86_400);

        // Dossier d'agent ancien sans fiche lisible : supprimé.
        let old_broken = tmp.0.join("20261101T100000Z-0a0b0f");
        fs::create_dir_all(&old_broken).unwrap();
        set_mtime(&old_broken, now - 20 * 86_400);
        // Dossier étranger ancien (nom qui n'est pas un identifiant) : jamais touché.
        let foreign = tmp.0.join("Documents");
        fs::create_dir_all(&foreign).unwrap();
        fs::write(foreign.join("important.txt"), "à garder").unwrap();
        set_mtime(&foreign, now - 400 * 86_400);
        // Lien symbolique au nom d'agent vers un dossier ancien : ni suivi, ni supprimé.
        let outside = TempDir::new("cleanup-outside");
        set_mtime(&outside.0, now - 400 * 86_400);
        let link = tmp.0.join("20261101T100000Z-0a0b1a");
        std::os::unix::fs::symlink(&outside.0, &link).unwrap();

        cleanup_agents(&tmp.0, 7, now);
        assert!(!old_done.exists(), "ancien terminé doit être supprimé");
        assert!(recent_done.exists(), "terminé récent doit être conservé");
        assert!(old_alive.exists(), "agent vivant ne doit jamais être supprimé");
        assert!(!old_broken.exists(), "dossier d'agent ancien sans fiche doit être supprimé");
        assert!(foreign.join("important.txt").exists(), "un dossier étranger ne doit jamais être supprimé");
        assert!(link.is_symlink() && outside.0.exists(), "un lien symbolique ne doit être ni suivi ni supprimé");
    }

    #[test]
    fn agent_id_shape() {
        assert!(is_agent_id("20261127T201530Z-4f3a9c"));
        assert!(is_agent_id(&generate_agent_id(parse_rfc3339("2026-11-27T20:15:30Z").unwrap())));
        assert!(!is_agent_id("Documents"));
        assert!(!is_agent_id("20261127T201530Z-4F3A9C"));
        assert!(!is_agent_id("20261127T201530Z-4f3a9c0"));
        assert!(!is_agent_id("2026112XT201530Z-4f3a9c"));
    }

    #[test]
    fn upsert_instructions_through_symlink_keeps_the_link() {
        let tmp = TempDir::new("instr-link");
        let target = tmp.0.join("dotfiles-CLAUDE.md");
        fs::write(&target, "# Règles\n").unwrap();
        let link = tmp.0.join("CLAUDE.md");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(upsert_instructions(&link).unwrap(), UpsertOutcome::Appended);
        assert!(link.is_symlink(), "le lien doit rester un lien");
        assert!(fs::read_to_string(&target).unwrap().contains(INSTRUCTIONS_START));
    }

    #[test]
    fn upsert_instructions_append_replace_idempotent_and_mode() {
        let tmp = TempDir::new("instr");
        let file = tmp.0.join("CLAUDE.md");
        fs::write(&file, "# Mes règles\n\nRègle 1.\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();

        let first = upsert_instructions(&file).unwrap();
        assert_eq!(first, UpsertOutcome::Appended);
        let content1 = fs::read_to_string(&file).unwrap();
        assert!(content1.starts_with("# Mes règles\n\nRègle 1.\n"));
        assert!(content1.contains(INSTRUCTIONS_START));
        assert!(content1.contains(INSTRUCTIONS_END));
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);

        // Idempotence et remplacement entre marqueurs.
        let second = upsert_instructions(&file).unwrap();
        assert_eq!(second, UpsertOutcome::Replaced);
        let content2 = fs::read_to_string(&file).unwrap();
        assert_eq!(content1, content2);
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);

        // Remplacement d'un bloc modifié entre marqueurs sans toucher autour.
        let modified = format!("Avant\n{INSTRUCTIONS_START}\nancien texte\n{INSTRUCTIONS_END}\nAprès\n");
        fs::write(&file, modified).unwrap();
        assert_eq!(upsert_instructions(&file).unwrap(), UpsertOutcome::Replaced);
        let content3 = fs::read_to_string(&file).unwrap();
        assert!(content3.starts_with("Avant\n"));
        assert!(content3.ends_with("\nAprès\n"));
        assert!(content3.contains("SIDETTY_AGENT_CMD"));
        assert!(!content3.contains("ancien texte"));
    }

    #[test]
    fn path_is_within_uses_components_not_string_prefix() {
        assert!(path_is_within(Path::new("/a/proj"), Path::new("/a/proj")));
        assert!(path_is_within(Path::new("/a/proj/sub/dir"), Path::new("/a/proj")));
        assert!(!path_is_within(Path::new("/a/proj-other"), Path::new("/a/proj")));
        assert!(!path_is_within(Path::new("/a/proj-other/sub"), Path::new("/a/proj")));
    }

    #[test]
    fn refresh_end_entry_follows_a_late_final_state() {
        i18n::with_lang(i18n::Lang::Fr, || {
            let tmp = TempDir::new("endfix");
            let mut agent = make_test_agent(AgentSource::Generic, tmp.0.join("output.log"), Vec::new());
            agent.state = AgentState::Interrupted;
            let mut entries = vec![LogEntry { kind: EntryKind::Plain, text: "ligne".into() }, end_line(&agent, 0).unwrap()];
            assert_eq!(entries[1].text, "? Interrompu");
            agent.state = AgentState::Cancelled;
            assert!(refresh_end_entry(&mut entries, &agent, 0));
            assert_eq!(entries[1].text, "■ Arrêté par l'utilisateur");
            assert_eq!(entries[0].text, "ligne");
            assert!(!refresh_end_entry(&mut entries, &agent, 0));
            agent.state = AgentState::Running;
            assert!(!refresh_end_entry(&mut entries, &agent, 0));
            let mut no_end = vec![LogEntry { kind: EntryKind::Plain, text: "x".into() }];
            agent.state = AgentState::Succeeded;
            assert!(!refresh_end_entry(&mut no_end, &agent, 0));
        });
    }

    #[test]
    fn stop_target_validation_and_stop_decision() {
        i18n::with_lang(i18n::Lang::Fr, || {
            let mut agent = make_test_agent(AgentSource::ClaudeCode, PathBuf::from("/tmp/x.log"), Vec::new());
            agent.pid = Some(999_999);
            agent.pid_start = Some(123);
            assert_eq!(stop_target(&agent), Err(StopError::NotStoppable));
            assert_eq!(StopError::NotStoppable.user_message(), "Cet agent ne peut pas être arrêté depuis sidetty");

            // Générique sans pid / sans pid_start.
            agent.source = AgentSource::Generic;
            agent.pid = None;
            assert_eq!(stop_target(&agent), Err(StopError::NotStoppable));
            agent.pid = Some(999_999);
            agent.pid_start = None;
            assert_eq!(stop_target(&agent), Err(StopError::NotStoppable));

            // PID hors bornes (0, 1, i32::MAX + 1) ou PID de sidetty lui-même.
            let my_pid = std::process::id();
            let my_start = read_pid_start(my_pid).unwrap();
            for bad_pid in [0u32, 1u32, i32::MAX as u32 + 1, my_pid] {
                agent.pid = Some(bad_pid);
                agent.pid_start = Some(my_start);
                assert_eq!(stop_target(&agent), Err(StopError::NotStoppable), "pid={bad_pid}");
            }

            // États non running → déjà terminé.
            for st in [AgentState::Succeeded, AgentState::Failed, AgentState::Cancelled, AgentState::Interrupted, AgentState::Stale] {
                agent.state = st;
                assert_eq!(stop_target(&agent), Err(StopError::AlreadyFinished), "state={st:?}");
            }
            assert_eq!(StopError::AlreadyFinished.user_message(), "L'agent est déjà terminé");

            // Décision SIGTERM / déjà demandé / SIGKILL selon horloge explicite.
            let t0 = Instant::now();
            assert_eq!(stop_decision(None, t0), StopDecision::AskTerm);
            assert_eq!(stop_decision(Some(t0), t0), StopDecision::AlreadyRequested);
            assert_eq!(stop_decision(Some(t0), t0 + Duration::from_millis(4_999)), StopDecision::AlreadyRequested);
            assert_eq!(stop_decision(Some(t0), t0 + Duration::from_secs(5)), StopDecision::AskKill);
            assert_eq!(stop_decision(Some(t0), t0 + Duration::from_secs(12)), StopDecision::AskKill);
        });
    }

    #[test]
    fn stop_agent_respects_pid_start_and_terminates_or_forces_child() {
        use std::io::BufRead;
        use std::os::unix::process::ExitStatusExt;
        use std::process::{Child, Command, Stdio};

        struct ChildGuard(Option<Child>);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                if let Some(mut c) = self.0.take() {
                    if c.try_wait().ok().flatten().is_none() {
                        let _ = c.kill();
                    }
                    let _ = c.wait();
                }
            }
        }

        // 1. Enfant sleep 30 : pid_start faux refusé (toujours vivant), pid_start juste → SIGTERM.
        let child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let mut guard = ChildGuard(Some(child));
        let start = read_pid_start(pid).expect("pid_start de l'enfant sleep");

        let mut agent = make_test_agent(AgentSource::Generic, PathBuf::from("/tmp/sleep.log"), Vec::new());
        agent.pid = Some(pid);
        agent.pid_start = Some(start + 1);
        assert_eq!(stop_agent(&agent, false), Err(StopError::AlreadyFinished));
        assert!(is_pid_alive(pid, Some(start)), "un pid_start faux ne doit pas tuer le processus");

        agent.pid_start = Some(start);
        assert_eq!(stop_target(&agent), Ok(pid));
        assert_eq!(stop_agent(&agent, false), Ok(()));

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut status = None;
        while Instant::now() < deadline {
            if let Some(st) = guard.0.as_mut().unwrap().try_wait().unwrap() {
                status = Some(st);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let st = status.expect("sleep 30 aurait dû se terminer après SIGTERM");
        assert_eq!(st.signal(), Some(libc::SIGTERM));
        guard.0 = None;

        // 2. Processus qui ignore SIGTERM : force=true envoie SIGKILL.
        let mut child2 = Command::new("sh")
            .args(["-c", "trap '' TERM; echo pret; exec sleep 30"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut ready_line = String::new();
        let mut reader = BufReader::new(child2.stdout.take().unwrap());
        reader.read_line(&mut ready_line).unwrap();
        assert_eq!(ready_line.trim(), "pret");
        let pid2 = child2.id();
        let mut guard2 = ChildGuard(Some(child2));
        let start2 = read_pid_start(pid2).expect("pid_start de sh/sleep");

        let mut agent2 = make_test_agent(AgentSource::Generic, PathBuf::from("/tmp/trap.log"), Vec::new());
        agent2.pid = Some(pid2);
        agent2.pid_start = Some(start2);

        // SIGTERM ignoré : le processus reste vivant.
        assert_eq!(stop_agent(&agent2, false), Ok(()));
        std::thread::sleep(Duration::from_millis(120));
        assert!(guard2.0.as_mut().unwrap().try_wait().unwrap().is_none(), "SIGTERM doit être ignoré");

        // SIGKILL force l'arrêt.
        assert_eq!(stop_agent(&agent2, true), Ok(()));
        let deadline2 = Instant::now() + Duration::from_secs(3);
        let mut status2 = None;
        while Instant::now() < deadline2 {
            if let Some(st) = guard2.0.as_mut().unwrap().try_wait().unwrap() {
                status2 = Some(st);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let st2 = status2.expect("le processus aurait dû être tué par SIGKILL");
        assert_eq!(st2.signal(), Some(libc::SIGKILL));
        guard2.0 = None;
    }

    #[test]
    fn broken_log_symlink_rejected_and_stray_end_marker_handled() {
        let tmp = TempDir::new("broken-log-symlink");
        let base = tmp.0.canonicalize().unwrap_or_else(|_| tmp.0.clone());
        let agents_root = base.join("agents");
        let sub = agents_root.join("20260417T100000Z-abc123");
        fs::create_dir_all(&sub).unwrap();
        std::os::unix::fs::symlink(base.join("outside-future.log"), sub.join("output.log")).unwrap();
        let rec = serde_json::json!({
            "protocol": 1,
            "id": "20260417T100000Z-abc123",
            "name": "escape",
            "project": base.to_string_lossy(),
            "started_at": "2026-04-17T10:00:00Z",
            "state": "succeeded",
            "log": "output.log",
        });
        fs::write(sub.join("agent.json"), serde_json::to_string(&rec).unwrap()).unwrap();
        assert!(scan_generic_agents(&agents_root, &[base.clone()], 1_776_420_000).is_empty());

        let stray = base.join("STRAY.md");
        fs::write(&stray, format!("{INSTRUCTIONS_END}\n# Docs\n{INSTRUCTIONS_START}\nancien\n{INSTRUCTIONS_END}\n")).unwrap();
        assert_eq!(upsert_instructions(&stray).unwrap(), UpsertOutcome::Replaced);
        let updated = fs::read_to_string(&stray).unwrap();
        assert_eq!(updated.matches(INSTRUCTIONS_START).count(), 1);
    }
}
