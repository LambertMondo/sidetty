//! Découverte des agents (sous-agents Claude Code et protocole générique sidetty),
//! états, nettoyage, rendu des journaux en lignes neutres et instructions pour les IA.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::i18n;
use crate::util;

pub const STALE_SECS: i64 = 15 * 60;
pub const RECENT_FINISHED_SECS: i64 = 10 * 60;
pub const GRACE_SECS: i64 = 30;
pub const MAX_PANEL_ROWS: usize = 5;
pub const HISTORY_LIMIT: usize = 20;
pub const SESSION_MAX_AGE_SECS: i64 = 24 * 3600;
pub const MAX_INITIAL_LOG_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_LINE_CHARS: usize = 4000;
pub const MAX_TOOL_RESULT_LINES: usize = 12;
pub const MAX_TOOL_SUMMARY_CHARS: usize = 200;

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
pub enum LogKind {
    Prompt,
    Text,
    Thinking,
    Tool,
    Result,
    Error,
    End,
}

impl LogKind {
    #[cfg(test)]
    pub fn tag(self) -> &'static str {
        match self {
            LogKind::Prompt => "prompt",
            LogKind::Text => "text",
            LogKind::Thinking => "thinking",
            LogKind::Tool => "tool",
            LogKind::Result => "result",
            LogKind::Error => "error",
            LogKind::End => "end",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    pub kind: LogKind,
    pub text: String,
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
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "sidetty-tui".to_string());
    format!("{exe} agent")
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
pub fn end_line(agent: &Agent, now: i64) -> Option<LogLine> {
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
    Some(LogLine { kind: LogKind::End, text })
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
        if let Ok(canon_dir) = sub_dir.canonicalize() {
            if let Ok(canon_log) = log_path.canonicalize() {
                if !canon_log.starts_with(&canon_dir) {
                    continue;
                }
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

fn tool_summary(name: &str, input: Option<&Value>) -> String {
    let obj = input.and_then(Value::as_object);
    let specific = match name {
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
    sanitize_text(&raw, MAX_TOOL_SUMMARY_CHARS)
}

fn push_multiline(out: &mut Vec<LogLine>, kind: LogKind, text: &str) {
    let normalized = text.replace("\r\n", "\n");
    for line in normalized.split('\n') {
        out.push(LogLine { kind, text: clean_text_line(line) });
    }
}

fn push_tool_result(out: &mut Vec<LogLine>, content: Option<&Value>, is_error: bool) {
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
        _ => return,
    };
    if raw.is_empty() {
        return;
    }
    let normalized = raw.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let kind = if is_error { LogKind::Error } else { LogKind::Result };
    for (idx, line) in lines.iter().take(MAX_TOOL_RESULT_LINES).enumerate() {
        let prefix = if idx == 0 { "↳ " } else { "  " };
        out.push(LogLine { kind, text: format!("{prefix}{}", clean_text_line(line)) });
    }
    if lines.len() > MAX_TOOL_RESULT_LINES {
        let extra = (lines.len() - MAX_TOOL_RESULT_LINES) as u64;
        let more = i18n::tr_n("… ({n} ligne de plus)", "… ({n} lignes de plus)", extra, &[]);
        out.push(LogLine { kind, text: format!("  {more}") });
    }
}

/// Rend une ligne JSON complète d'un journal Claude Code (`.jsonl`).
pub fn render_claude_jsonl_line(line: &str, seen_prompt: &mut bool) -> Vec<LogLine> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return Vec::new();
    };
    let Some(obj) = val.as_object() else {
        return Vec::new();
    };
    let Some(line_type) = obj.get("type").and_then(Value::as_str) else {
        return Vec::new();
    };
    if line_type == "attachment" || line_type.starts_with("api-request") {
        return Vec::new();
    }
    let Some(content) = obj.get("message").and_then(|m| m.get("content")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    match line_type {
        "user" => match content {
            Value::String(s) => {
                if !*seen_prompt {
                    *seen_prompt = true;
                    out.push(LogLine { kind: LogKind::Prompt, text: format!("▶ {}", i18n::tr("Consigne")) });
                }
                push_multiline(&mut out, LogKind::Text, s);
            }
            Value::Array(blocks) => {
                for block in blocks {
                    let Some(b) = block.as_object() else { continue };
                    match b.get("type").and_then(Value::as_str) {
                        Some("tool_result") => {
                            let is_error = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                            push_tool_result(&mut out, b.get("content"), is_error);
                        }
                        Some("text") => {
                            if let Some(t) = b.get("text").and_then(Value::as_str) {
                                if !*seen_prompt {
                                    *seen_prompt = true;
                                    out.push(LogLine { kind: LogKind::Prompt, text: format!("▶ {}", i18n::tr("Consigne")) });
                                }
                                push_multiline(&mut out, LogKind::Text, t);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        },
        "assistant" => match content {
            Value::String(s) => push_multiline(&mut out, LogKind::Text, s),
            Value::Array(blocks) => {
                for block in blocks {
                    let Some(b) = block.as_object() else { continue };
                    match b.get("type").and_then(Value::as_str) {
                        Some("thinking") => {
                            out.push(LogLine { kind: LogKind::Thinking, text: format!("· {}", i18n::tr("réflexion")) });
                        }
                        Some("text") => {
                            if let Some(t) = b.get("text").and_then(Value::as_str) {
                                push_multiline(&mut out, LogKind::Text, t);
                            }
                        }
                        Some("tool_use") => {
                            let name = b.get("name").and_then(Value::as_str).unwrap_or("?");
                            let summary = tool_summary(name, b.get("input"));
                            let text = if summary.is_empty() {
                                format!("⚙ {name}")
                            } else {
                                format!("⚙ {name} {summary}")
                            };
                            out.push(LogLine { kind: LogKind::Tool, text });
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        },
        _ => {}
    }
    out
}

/// Lecteur incrémental d'un journal d'agent (2 derniers Mio à l'ouverture, puis suite).
#[derive(Clone, Debug)]
pub struct LogTailer {
    pub path: PathBuf,
    pub format: LogFormat,
    pub offset: u64,
    pub initialized: bool,
    pub partial: Vec<u8>,
    pub seen_prompt: bool,
}

impl LogTailer {
    pub fn new(path: PathBuf, format: LogFormat) -> Self {
        Self { path, format, offset: 0, initialized: false, partial: Vec::new(), seen_prompt: false }
    }

    /// Lit les nouvelles lignes apparues depuis le dernier appel.
    /// Si `eof_flush` est vrai (agent terminé), vide la fin de ligne texte sans `\n`.
    pub fn read_next(&mut self, eof_flush: bool) -> Vec<LogLine> {
        let Ok(mut file) = File::open(&self.path) else {
            return Vec::new();
        };
        let Ok(meta) = file.metadata() else {
            return Vec::new();
        };
        let len = meta.len();
        let mut raw = Vec::new();
        if !self.initialized {
            self.initialized = true;
            if len > MAX_INITIAL_LOG_BYTES {
                let start = len - MAX_INITIAL_LOG_BYTES;
                if file.seek(SeekFrom::Start(start)).is_ok() && file.read_to_end(&mut raw).is_ok() {
                    self.offset = start + raw.len() as u64;
                    if let Some(nl) = raw.iter().position(|&b| b == b'\n') {
                        raw.drain(..=nl);
                    } else {
                        raw.clear();
                    }
                }
            } else if file.read_to_end(&mut raw).is_ok() {
                self.offset = raw.len() as u64;
            }
        } else {
            if len < self.offset {
                self.offset = 0;
                self.partial.clear();
            }
            if len > self.offset && file.seek(SeekFrom::Start(self.offset)).is_ok() && file.read_to_end(&mut raw).is_ok() {
                self.offset += raw.len() as u64;
            }
        }

        let mut buf = std::mem::take(&mut self.partial);
        buf.extend_from_slice(&raw);
        let mut out = Vec::new();
        let mut start = 0;
        for (idx, &b) in buf.iter().enumerate() {
            if b == b'\n' {
                let slice = &buf[start..idx];
                self.push_raw_line(slice, &mut out);
                start = idx + 1;
            }
        }
        let remainder = &buf[start..];
        if !remainder.is_empty() {
            if eof_flush {
                match self.format {
                    LogFormat::ClaudeJsonl => {
                        let text = String::from_utf8_lossy(remainder);
                        let lines = render_claude_jsonl_line(&text, &mut self.seen_prompt);
                        if !lines.is_empty() {
                            out.extend(lines);
                        } else {
                            self.partial.extend_from_slice(remainder);
                        }
                    }
                    LogFormat::Text | LogFormat::StreamJson => {
                        self.push_raw_line(remainder, &mut out);
                    }
                }
            } else {
                self.partial.extend_from_slice(remainder);
            }
        }
        out
    }

    fn push_raw_line(&mut self, bytes: &[u8], out: &mut Vec<LogLine>) {
        let text = String::from_utf8_lossy(bytes);
        match self.format {
            LogFormat::ClaudeJsonl => {
                out.extend(render_claude_jsonl_line(&text, &mut self.seen_prompt));
            }
            LogFormat::Text | LogFormat::StreamJson => {
                out.push(LogLine { kind: LogKind::Text, text: clean_text_line(&text) });
            }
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

    let (new_content, outcome) = if let (Some(start), Some(end)) = (content.find(INSTRUCTIONS_START), content.find(INSTRUCTIONS_END)) {
        if start < end {
            let end_pos = end + INSTRUCTIONS_END.len();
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
            let check_expected = |log_path: &Path, fmt: LogFormat, expected_name: &str| {
                let mut tailer = LogTailer::new(log_path.to_path_buf(), fmt);
                let rendered = tailer.read_next(false);
                let got: Vec<String> = rendered.iter().map(|l| format!("{}|{}", l.kind.tag(), l.text)).collect();
                let exp_raw = fs::read_to_string(fixtures_root().join("expected").join(expected_name)).unwrap();
                let exp: Vec<String> = exp_raw.lines().map(String::from).collect();
                assert_eq!(got, exp, "rendu différent pour {expected_name}");
            };
            check_expected(&by_id["running"].log_path, LogFormat::ClaudeJsonl, "claude-running.txt");
            check_expected(&by_id["finished"].log_path, LogFormat::ClaudeJsonl, "claude-finished.txt");
            check_expected(&g_by_id["20261127T200000Z-a1b2c3"].log_path, LogFormat::Text, "generic-running.txt");
        });
    }

    #[test]
    fn incremental_tailer_handles_partial_json_and_appends() {
        i18n::with_lang(i18n::Lang::Fr, || {
            let tmp = TempDir::new("tail");
            let log = tmp.0.join("agent.jsonl");
            fs::write(&log, "{\"type\":\"user\",\"message\":{\"content\":\"Salut\"}}\n{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"part").unwrap();
            let mut tailer = LogTailer::new(log.clone(), LogFormat::ClaudeJsonl);
            let first = tailer.read_next(false);
            assert_eq!(first.len(), 2);
            assert_eq!(first[0].kind, LogKind::Prompt);
            assert_eq!(first[1].text, "Salut");
            assert!(!tailer.partial.is_empty());

            let mut f = OpenOptions::new().append(true).open(&log).unwrap();
            f.write_all(b"ie 2\"}]}}\n").unwrap();
            drop(f);
            let second = tailer.read_next(false);
            assert_eq!(second.len(), 1);
            assert_eq!(second[0].text, "partie 2");
            assert!(tailer.partial.is_empty());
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
}
