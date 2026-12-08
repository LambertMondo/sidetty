//! Internationalisation : français (langue source) et anglais.
//! Le catalogue anglais et les prompts de commit sont partagés avec la version GTK
//! (`i18n/` à la racine du dépôt, intégrés au binaire à la compilation).

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(test)]
use std::cell::Cell;

const EN_CATALOG: &str = include_str!("../assets/i18n/en.toml");
const COMMIT_PROMPT_FR: &str = include_str!("../assets/i18n/commit_prompt.fr.txt");
const COMMIT_PROMPT_EN: &str = include_str!("../assets/i18n/commit_prompt.en.txt");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Fr,
    En,
}

/// Langue du processus : français (0) tant que `init` n'a pas été appelé.
static GLOBAL_LANG: AtomicU8 = AtomicU8::new(0);

#[cfg(test)]
thread_local! {
    /// Surcharge par thread réservée aux tests pour éviter toute interférence en parallèle.
    static THREAD_LANG: Cell<Option<Lang>> = const { Cell::new(None) };
}

pub fn current() -> Lang {
    #[cfg(test)]
    if let Some(lang) = THREAD_LANG.with(Cell::get) {
        return lang;
    }
    match GLOBAL_LANG.load(Ordering::Relaxed) {
        1 => Lang::En,
        _ => Lang::Fr,
    }
}

fn parse_locale_code(raw: &str) -> Lang {
    let code = raw.trim().split(['_', '.', '@', '-']).next().unwrap_or("");
    if code.eq_ignore_ascii_case("fr") { Lang::Fr } else { Lang::En }
}

/// Détermine la langue à partir du réglage utilisateur et de l'environnement POSIX.
pub fn detect(setting: Option<&str>, env: impl Fn(&str) -> Option<String>) -> Lang {
    if let Some(s) = setting {
        match s.trim().to_ascii_lowercase().as_str() {
            "fr" => return Lang::Fr,
            "en" => return Lang::En,
            _ => {}
        }
    }
    if let Some(val) = env("LANGUAGE") {
        let first = val.split(':').next().unwrap_or("").trim();
        if !first.is_empty() {
            return parse_locale_code(first);
        }
    }
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Some(val) = env(var) {
            if !val.trim().is_empty() {
                return parse_locale_code(&val);
            }
        }
    }
    Lang::En
}

/// Fixe la langue du processus (appelé au démarrage).
pub fn init(lang: Lang) {
    let code = match lang {
        Lang::Fr => 0,
        Lang::En => 1,
    };
    GLOBAL_LANG.store(code, Ordering::Relaxed);
}

#[cfg(test)]
pub fn with_lang<R>(lang: Lang, f: impl FnOnce() -> R) -> R {
    struct Guard(Option<Lang>);
    impl Drop for Guard {
        fn drop(&mut self) {
            THREAD_LANG.with(|cell| cell.set(self.0));
        }
    }
    let prev = THREAD_LANG.with(|cell| cell.replace(Some(lang)));
    let _guard = Guard(prev);
    f()
}

fn parse_catalog(src: &str) -> Result<HashMap<String, String>, String> {
    let table: toml::Table = src.parse().map_err(|e: toml::de::Error| e.to_string())?;
    let mut map = HashMap::with_capacity(table.len());
    for (k, v) in table {
        let Some(s) = v.as_str() else {
            return Err(format!("valeur non textuelle pour la clé « {k} »"));
        };
        map.insert(k, s.to_string());
    }
    Ok(map)
}

fn catalog() -> &'static HashMap<String, String> {
    static EN: OnceLock<HashMap<String, String>> = OnceLock::new();
    EN.get_or_init(|| parse_catalog(EN_CATALOG).unwrap_or_default())
}

/// Traduit une clé française ; retombe sur le français si la clé est absente.
pub fn tr(s: &'static str) -> &'static str {
    match current() {
        Lang::Fr => s,
        Lang::En => catalog().get(s).map(String::as_str).unwrap_or(s),
    }
}

/// Remplace littéralement chaque `{nom}` présent dans `template` en un seul passage.
fn substitute<'a>(template: &str, lookup: impl Fn(&str) -> Option<&'a str>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}') {
            let name = &after[..close];
            if !name.contains('{') {
                if let Some(val) = lookup(name) {
                    out.push_str(val);
                    rest = &after[close + 1..];
                    continue;
                }
            }
        }
        out.push('{');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Traduit et substitue les paramètres nommés `{nom}`.
pub fn trf(s: &'static str, args: &[(&str, &str)]) -> String {
    let template = tr(s);
    substitute(template, |name| args.iter().find(|(k, _)| *k == name).map(|(_, v)| *v))
}

/// Traduit une forme singulier/pluriel et substitue `{n}` automatiquement.
pub fn tr_n(one: &'static str, other: &'static str, n: u64, args: &[(&str, &str)]) -> String {
    let lang = current();
    let singular = match lang {
        Lang::Fr => n <= 1,
        Lang::En => n == 1,
    };
    let template = tr(if singular { one } else { other });
    let n_str = n.to_string();
    substitute(template, |name| {
        if name == "n" {
            Some(n_str.as_str())
        } else {
            args.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
        }
    })
}

/// Marque une clé française traduite plus tard (tables statiques, constantes).
pub const fn n_(s: &'static str) -> &'static str {
    s
}

/// Consigne de rédaction du message de commit dans la langue active.
pub fn commit_prompt() -> &'static str {
    match current() {
        Lang::Fr => COMMIT_PROMPT_FR,
        Lang::En => COMMIT_PROMPT_EN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn placeholders(s: &str) -> BTreeSet<&str> {
        let mut set = BTreeSet::new();
        let mut rest = s;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            if let Some(close) = after.find('}') {
                let name = &after[..close];
                if !name.is_empty() && !name.contains('{') {
                    set.insert(name);
                    rest = &after[close + 1..];
                    continue;
                }
            }
            rest = after;
        }
        set
    }

    #[test]
    fn catalog_parses_and_placeholders_match() {
        let map = parse_catalog(EN_CATALOG).expect("i18n/en.toml invalide");
        for (key, value) in &map {
            assert_eq!(
                placeholders(key),
                placeholders(value),
                "placeholders différents pour la clé « {key} » → « {value} »"
            );
        }
    }

    #[test]
    fn detect_rules() {
        let empty = |_: &str| None;
        assert_eq!(detect(Some("fr"), empty), Lang::Fr);
        assert_eq!(detect(Some("en"), empty), Lang::En);
        assert_eq!(detect(Some("FR"), empty), Lang::Fr);
        assert_eq!(detect(Some("EN"), empty), Lang::En);
        assert_eq!(detect(None, empty), Lang::En);
        assert_eq!(detect(Some("auto"), empty), Lang::En);

        let from = |pairs: &[(&str, &str)]| {
            let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            move |k: &str| map.get(k).cloned()
        };

        // Réglage explicite prioritaire sur l'environnement.
        assert_eq!(detect(Some("en"), from(&[("LANG", "fr_FR.UTF-8")])), Lang::En);
        assert_eq!(detect(Some("fr"), from(&[("LANG", "en_US.UTF-8")])), Lang::Fr);

        // LANGUAGE avec plusieurs éléments : le premier prévaut.
        assert_eq!(detect(Some("auto"), from(&[("LANGUAGE", "fr_FR:en_US"), ("LANG", "en_US.UTF-8")])), Lang::Fr);
        assert_eq!(detect(Some("auto"), from(&[("LANGUAGE", "en:fr"), ("LANG", "fr_FR.UTF-8")])), Lang::En);
        assert_eq!(detect(Some("auto"), from(&[("LANGUAGE", ""), ("LANG", "fr_FR.UTF-8")])), Lang::Fr);

        // LC_ALL prioritaire sur LC_MESSAGES et LANG.
        assert_eq!(detect(None, from(&[("LC_ALL", "C"), ("LANG", "fr_FR.UTF-8")])), Lang::En);
        assert_eq!(detect(None, from(&[("LC_ALL", "POSIX"), ("LANG", "fr_FR.UTF-8")])), Lang::En);
        assert_eq!(detect(None, from(&[("LC_ALL", ""), ("LC_MESSAGES", "fr_BE.UTF-8"), ("LANG", "en_US.UTF-8")])), Lang::Fr);

        // Variantes locales françaises et valeur inconnue → auto.
        assert_eq!(detect(None, from(&[("LANG", "fr_CA.UTF-8@euro")])), Lang::Fr);
        assert_eq!(detect(Some("de"), from(&[("LANG", "fr_FR.UTF-8")])), Lang::Fr);
        assert_eq!(detect(Some("de"), from(&[("LANG", "en_US.UTF-8")])), Lang::En);
    }

    #[test]
    fn tr_trf_tr_n_and_fallback() {
        with_lang(Lang::Fr, || {
            assert_eq!(tr("Lecture du dépôt…"), "Lecture du dépôt…");
            assert_eq!(tr("clé absente du catalogue"), "clé absente du catalogue");
            assert_eq!(trf("Bonjour {name} !", &[("name", "Alice")]), "Bonjour Alice !");
            // Règle française : 0 et 1 au singulier, >= 2 au pluriel.
            assert_eq!(tr_n("{n} fichier modifié", "{n} fichiers modifiés", 0, &[]), "0 fichier modifié");
            assert_eq!(tr_n("{n} fichier modifié", "{n} fichiers modifiés", 1, &[]), "1 fichier modifié");
            assert_eq!(tr_n("{n} fichier modifié", "{n} fichiers modifiés", 2, &[]), "2 fichiers modifiés");
            assert!(commit_prompt().ends_with("Derniers commits du dépôt :\n"));
        });

        with_lang(Lang::En, || {
            assert_eq!(tr("Lecture du dépôt…"), "Reading repository…");
            // Clé absente : retombe sur le texte français.
            assert_eq!(tr("clé absente du catalogue"), "clé absente du catalogue");
            // Règle anglaise : seul 1 est au singulier (0 et 2 au pluriel).
            assert_eq!(tr_n("{n} fichier modifié", "{n} fichiers modifiés", 0, &[]), "0 changed files");
            assert_eq!(tr_n("{n} fichier modifié", "{n} fichiers modifiés", 1, &[]), "1 changed file");
            assert_eq!(tr_n("{n} fichier modifié", "{n} fichiers modifiés", 2, &[]), "2 changed files");
            // Une valeur contenant des accolades n'est pas réinterprétée.
            assert_eq!(trf("A {x} B {y}", &[("x", "{y}"), ("y", "ok")]), "A {y} B ok");
            assert!(commit_prompt().ends_with("Recent commits in this repository:\n"));
        });
    }
}
