//! Menu d'une branche de la liste des projets (clic droit, ou `Espace` au clavier). Sa première
//! entrée est aussi l'action d'un clic ou d'`Entrée` sur la ligne : un clic n'est jamais une
//! bascule, qui changerait les fichiers du dépôt sous les programmes qui y travaillent.
//!
//! Mêmes entrées, même ordre que la version de bureau (`gtk/sidetty/ui/dialogs/branch_menu.py`),
//! vérifiés sur `tests/fixtures/branches/cases.toml`.

use crate::i18n;

/// Entrées pour une branche : celle du dossier du dépôt (`current`), une branche déjà ouverte dans
/// un worktree, ou une branche ouverte nulle part.
pub fn entry_ids(current: bool, has_worktree: bool) -> Vec<&'static str> {
    if current {
        vec!["open-project"]
    } else if has_worktree {
        vec!["open-worktree"]
    } else {
        vec!["new-worktree", "switch"]
    }
}

/// Libellé traduit d'une entrée.
pub fn label(id: &str) -> &'static str {
    match id {
        "open-project" => i18n::tr("Ouvrir le dossier du dépôt"),
        "open-worktree" => i18n::tr("Ouvrir son worktree"),
        "new-worktree" => i18n::tr("Ouvrir dans un nouveau worktree…"),
        "switch" => i18n::tr("Basculer le dépôt sur cette branche"),
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn shared_fixtures_entries() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/branches/cases.toml");
        let table: toml::Table = fs::read_to_string(path).unwrap().parse().unwrap();
        let cases = table["menu"].as_array().unwrap();
        assert_eq!(cases.len(), 3);
        for case in cases {
            let state = case["state"].as_str().unwrap();
            let expected: Vec<&str> = case["expected"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            let got = entry_ids(state == "current", state == "worktree");
            assert_eq!(got, expected, "état {state}");
            for id in got {
                assert!(!label(id).is_empty(), "libellé manquant pour {id}");
            }
        }
    }
}
