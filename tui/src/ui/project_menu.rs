//! Menu d'un projet (clic droit sur la liste des projets, ou `Espace` au clavier).
//!
//! Mêmes entrées, même ordre que la version de bureau (`gtk/sidetty/ui/dialogs/project_menu.py`), vérifiés
//! sur `tests/fixtures/project_menu/cases.toml`.

use crate::i18n;

/// Séparateur entre deux groupes d'entrées.
pub const SEPARATOR: &str = "-";

/// Identifiants des entrées, dans l'ordre d'affichage.
pub fn entry_ids(is_git: bool, linked_worktree: bool) -> Vec<&'static str> {
    let mut ids = vec!["new-terminal", "quick-open", "search", "editor", SEPARATOR];
    if is_git {
        ids.push("new-worktree");
    }
    if linked_worktree {
        ids.push("remove-worktree");
    }
    if is_git || linked_worktree {
        ids.push(SEPARATOR);
    }
    ids.push("remove");
    ids
}

/// Libellé traduit et raccourci traduit (vide s'il n'y en a pas) d'une entrée.
pub fn label_and_shortcut(id: &str) -> (&'static str, &'static str) {
    match id {
        "new-terminal" => (i18n::tr("Nouveau terminal"), i18n::tr("Alt+Maj+T")),
        "quick-open" => (i18n::tr("Ouvrir un fichier…"), i18n::tr("Alt+Maj+L")),
        "search" => (i18n::tr("Rechercher dans ce projet…"), i18n::tr("Alt+Maj+M")),
        "editor" => (i18n::tr("Ouvrir dans l'éditeur"), ""),
        "new-worktree" => (i18n::tr("Nouveau worktree…"), ""),
        "remove-worktree" => (i18n::tr("Supprimer ce worktree…"), ""),
        "remove" => (i18n::tr("Retirer de la liste"), ""),
        _ => ("", ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn shared_fixtures_entries() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/project_menu/cases.toml");
        let raw = fs::read_to_string(path).expect("tests/fixtures/project_menu/cases.toml manquant");
        let table: toml::Table = raw.parse().expect("cases.toml invalide");
        let cases = table["case"].as_array().unwrap();
        assert!(cases.len() >= 3);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let expected: Vec<&str> = case["expected"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            let got = entry_ids(case["git"].as_bool().unwrap(), case["linked"].as_bool().unwrap());
            assert_eq!(got, expected, "cas {name}");
            for id in got.iter().filter(|id| **id != SEPARATOR) {
                assert!(!label_and_shortcut(id).0.is_empty(), "libellé manquant pour {id}");
            }
        }
    }
}
