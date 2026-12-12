//! Vérification des nouvelles versions : au plus une requête par jour vers l'API des releases
//! GitHub (`curl`, ou `wget`, hors du fil de l'interface), résultat gardé dans
//! `update-check.json` (partagé avec la version GTK, voir `gtk/sidetty/launch/update.py`).
//! Désactivable avec `check_updates = false`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::util::config_dir;

pub const REPO: &str = "LambertMondo/sidetty";
/// Intervalle minimal entre deux requêtes (secondes).
pub const CHECK_INTERVAL: i64 = 24 * 3600;
const INSTALLER_URL: &str = "https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh";

/// Une version publiée plus récente que celle qui tourne.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Sans le `v` du tag : `0.6.0`.
    pub version: String,
    /// Page des notes de version.
    pub url: String,
}

/// Contenu de `update-check.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cache {
    /// Date (secondes Unix) de la dernière requête réussie ou non.
    #[serde(default)]
    pub checked_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Version que l'utilisateur a choisi d'ignorer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
}

/// `v0.6.0` ou `0.6.0` → `(0, 6, 0)`. Les préversions (`-rc1`) ne comptent pas.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    if text.contains(['-', '+']) {
        return None;
    }
    let mut parts = text.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    parts.next().is_none().then_some((major, minor, patch))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Lit la réponse de `GET /repos/{REPO}/releases/latest`.
pub fn parse_release(json: &str) -> Option<Release> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    if value.get("draft").and_then(|v| v.as_bool()) == Some(true)
        || value.get("prerelease").and_then(|v| v.as_bool()) == Some(true)
    {
        return None;
    }
    let tag = value.get("tag_name")?.as_str()?;
    parse_version(tag)?;
    let version = tag.trim().trim_start_matches('v').to_string();
    let url = value
        .get("html_url")
        .and_then(|v| v.as_str())
        .filter(|u| u.starts_with("https://"))
        .map(String::from)
        .unwrap_or_else(|| release_url(&version));
    Some(Release { version, url })
}

pub fn release_url(version: &str) -> String {
    format!("https://github.com/{REPO}/releases/tag/v{version}")
}

pub fn cache_path() -> PathBuf {
    config_dir().join("update-check.json")
}

pub fn load_cache(path: &Path) -> Cache {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_cache(path: &Path, cache: &Cache) {
    let Ok(text) = serde_json::to_string_pretty(cache) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    if std::fs::write(&tmp, text + "\n").is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Faut-il interroger GitHub ? (jamais fait, plus d'un jour, ou horloge revenue en arrière)
pub fn due(cache: &Cache, now: i64) -> bool {
    now - cache.checked_at >= CHECK_INTERVAL || cache.checked_at > now
}

/// Version à proposer d'après le cache : plus récente que `current` et non ignorée.
pub fn pending(cache: &Cache, current: &str) -> Option<Release> {
    let latest = cache.latest.as_deref()?;
    if !is_newer(latest, current) || cache.skipped.as_deref() == Some(latest) {
        return None;
    }
    let url = cache.url.clone().filter(|u| u.starts_with("https://")).unwrap_or_else(|| release_url(latest));
    Some(Release { version: latest.to_string(), url })
}

/// Enregistre le résultat d'une requête dans le cache (`None` : échec, on réessaiera demain).
pub fn record(cache: &mut Cache, release: Option<&Release>, now: i64) {
    cache.checked_at = now;
    if let Some(r) = release {
        cache.latest = Some(r.version.clone());
        cache.url = Some(r.url.clone());
    }
}

/// Interroge GitHub (bloquant : à appeler hors du fil de l'interface).
pub fn fetch() -> Result<Release, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let agent = format!("sidetty/{}", env!("CARGO_PKG_VERSION"));
    let attempts: [(&str, Vec<String>); 2] = [
        (
            "curl",
            ["-fsSL", "--max-time", "10", "-H", "Accept: application/vnd.github+json", "-A", &agent, &url]
                .map(String::from)
                .to_vec(),
        ),
        ("wget", ["-q", "-O", "-", "--timeout=10", "-U", &agent, &url].map(String::from).to_vec()),
    ];
    let mut last_err = String::from("curl et wget introuvables");
    for (program, args) in attempts {
        let output = match Command::new(program).args(&args).stdin(Stdio::null()).stderr(Stdio::null()).output() {
            Ok(o) => o,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        if !output.status.success() {
            last_err = format!("{program} : {}", output.status);
            break;
        }
        return parse_release(&String::from_utf8_lossy(&output.stdout)).ok_or_else(|| "réponse inattendue".into());
    }
    Err(last_err)
}

/// Commande qui installe la nouvelle version, d'après l'emplacement de l'exécutable
/// (`None` : installation gérée ailleurs, Nix ou build local, on montre seulement les notes).
pub fn install_command(exe: &Path, home: &Path, in_path: impl Fn(&str) -> bool, writable: impl Fn(&Path) -> bool) -> Option<String> {
    let text = exe.to_string_lossy();
    if text.starts_with("/nix/store/") || text.contains("/target/release/") || text.contains("/target/debug/") {
        return None;
    }
    if text.contains("/node_modules/") {
        return Some("npm install -g sidetty".into());
    }
    let dir = exe.parent()?;
    let cargo_home = std::env::var_os("CARGO_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".cargo"));
    if dir == cargo_home.join("bin") {
        return Some(if in_path("cargo-binstall") {
            "cargo binstall -y sidetty-tui".into()
        } else {
            "cargo install sidetty-tui --locked".into()
        });
    }
    if !writable(dir) {
        return None;
    }
    let base = format!("curl -fsSL {INSTALLER_URL} | ");
    if dir == home.join(".local/bin") {
        Some(base + "sh")
    } else {
        Some(format!("{base}SIDETTY_INSTALL_DIR={} sh", shell_quote(&dir.to_string_lossy())))
    }
}

fn shell_quote(text: &str) -> String {
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c)) {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

pub fn dir_writable(dir: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) else { return false };
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically_and_skip_prereleases() {
        assert_eq!(parse_version("v0.5.0"), Some((0, 5, 0)));
        assert_eq!(parse_version("1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("v0.6.0-rc1"), None);
        assert_eq!(parse_version("main"), None);
        assert!(is_newer("v0.10.0", "0.9.3"));
        assert!(is_newer("0.5.1", "0.5.0"));
        assert!(!is_newer("0.5.0", "0.5.0"));
        assert!(!is_newer("0.4.9", "0.5.0"));
        assert!(!is_newer("garbage", "0.5.0"));
    }

    #[test]
    fn release_json_is_parsed_like_the_github_api() {
        let json = r#"{"tag_name":"v0.6.0","html_url":"https://github.com/LambertMondo/sidetty/releases/tag/v0.6.0","draft":false,"prerelease":false}"#;
        assert_eq!(
            parse_release(json),
            Some(Release { version: "0.6.0".into(), url: "https://github.com/LambertMondo/sidetty/releases/tag/v0.6.0".into() })
        );
        assert_eq!(parse_release(r#"{"tag_name":"v0.7.0","prerelease":true}"#), None);
        assert_eq!(parse_release(r#"{"message":"Not Found"}"#), None);
        // Lien absent ou non https : page de la release construite à partir du tag.
        assert_eq!(parse_release(r#"{"tag_name":"0.6.1","html_url":"javascript:x"}"#).unwrap().url, release_url("0.6.1"));
    }

    #[test]
    fn cache_decides_when_to_check_and_what_to_show() {
        let mut cache = Cache::default();
        assert!(due(&cache, 1_000_000));
        record(&mut cache, Some(&Release { version: "0.6.0".into(), url: release_url("0.6.0") }), 1_000_000);
        assert!(!due(&cache, 1_000_000 + 3600));
        assert!(due(&cache, 1_000_000 + CHECK_INTERVAL));
        assert!(due(&cache, 999_000), "horloge revenue en arrière");
        assert_eq!(pending(&cache, "0.5.0").map(|r| r.version), Some("0.6.0".into()));
        assert_eq!(pending(&cache, "0.6.0"), None);
        cache.skipped = Some("0.6.0".into());
        assert_eq!(pending(&cache, "0.5.0"), None);
        // Un échec garde la dernière version connue.
        record(&mut cache, None, 2_000_000);
        assert_eq!(cache.latest.as_deref(), Some("0.6.0"));
        assert_eq!(cache.checked_at, 2_000_000);

        let dir = std::env::temp_dir().join(format!("sidetty-update-{}", std::process::id()));
        let path = dir.join("update-check.json");
        save_cache(&path, &cache);
        assert_eq!(load_cache(&path), cache);
        assert_eq!(load_cache(&dir.join("absent.json")), Cache::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_command_follows_how_sidetty_was_installed() {
        let home = Path::new("/home/u");
        let yes = |_: &Path| true;
        let none = |_: &str| false;
        let cmd = |exe: &str| install_command(Path::new(exe), home, none, yes);
        assert_eq!(cmd("/home/u/.local/bin/sidetty-tui").as_deref(), Some("curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | sh"));
        assert_eq!(
            cmd("/opt/my tools/sidetty-tui").as_deref(),
            Some("curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | SIDETTY_INSTALL_DIR='/opt/my tools' sh")
        );
        assert_eq!(cmd("/usr/lib/node_modules/sidetty/vendor/sidetty-tui").as_deref(), Some("npm install -g sidetty"));
        assert_eq!(cmd("/nix/store/abc-sidetty/bin/sidetty-tui"), None);
        assert_eq!(cmd("/home/u/src/sidetty/tui/target/release/sidetty-tui"), None);
        if std::env::var_os("CARGO_HOME").is_none() {
            assert_eq!(cmd("/home/u/.cargo/bin/sidetty-tui").as_deref(), Some("cargo install sidetty-tui --locked"));
            assert_eq!(
                install_command(Path::new("/home/u/.cargo/bin/sidetty-tui"), home, |p| p == "cargo-binstall", yes).as_deref(),
                Some("cargo binstall -y sidetty-tui")
            );
        }
        // Dossier système sans droit d'écriture : pas de commande.
        assert_eq!(install_command(Path::new("/usr/bin/sidetty-tui"), home, none, |_| false), None);
    }
}
