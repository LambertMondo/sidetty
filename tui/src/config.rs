//! Réglages utilisateur lus depuis `~/.config/sidetty/config.toml` (partagé avec la version GTK).

use std::time::Duration;

use crate::i18n;
use crate::util::config_dir;

const DEFAULT_SCROLLBACK: usize = 10_000;
const DEFAULT_POLL_SECS: u64 = 3;
const DEFAULT_AGENTS_RETENTION_DAYS: u64 = 7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub scrollback: usize,
    pub shell: Option<String>,
    pub poll_interval: Duration,
    pub commit_message_command: Option<Vec<String>>,
    pub language: Option<String>,
    pub agents: bool,
    pub agents_retention_days: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            scrollback: DEFAULT_SCROLLBACK,
            shell: None,
            poll_interval: Duration::from_secs(DEFAULT_POLL_SECS),
            commit_message_command: None,
            language: None,
            agents: true,
            agents_retention_days: DEFAULT_AGENTS_RETENTION_DAYS,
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

    // Même règle que GTK : `max(1, int(… or 3))`.
    if let Some(n) = table.get("poll_interval").and_then(|v| v.as_integer()) {
        if n != 0 {
            settings.poll_interval = Duration::from_secs(n.max(1) as u64);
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
}
