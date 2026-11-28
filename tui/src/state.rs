//! État persistant de la version terminal (liste des projets, préférences d'affichage).

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

use crate::util::config_dir;

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct State {
    pub projects: Vec<PathBuf>,
    pub active_project: Option<PathBuf>,
    pub sidebar_width: Option<u16>,
    pub graph_all_branches: Option<bool>,
    pub theme: Option<String>,
    pub graph_height: Option<u16>,
    pub viewer_width: Option<u16>,
    pub setup_done: bool,
    pub sidebar_collapsed: bool,
    pub collapsed_cards: Vec<String>,
}

fn path() -> PathBuf {
    config_dir().join("tui-state.json")
}

impl State {
    pub fn load() -> State {
        if let Ok(text) = fs::read_to_string(path()) {
            if let Ok(state) = serde_json::from_str(&text) {
                return state;
            }
        }
        // Ancien nom du projet (~/.config/terminux) : on reprend ses réglages.
        let old_dir = crate::util::home_dir().join(".config").join("terminux");
        if std::env::var_os("SIDETTY_CONFIG_DIR").is_none() {
            if let Ok(text) = fs::read_to_string(old_dir.join("tui-state.json")) {
                if let Ok(state) = serde_json::from_str::<State>(&text) {
                    return state;
                }
            }
        }
        // Premier lancement : on reprend les projets de la version graphique.
        let mut state = State::default();
        let gui_state = fs::read_to_string(config_dir().join("state.json")).or_else(|_| fs::read_to_string(old_dir.join("state.json")));
        if let Ok(text) = gui_state {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(list) = value.get("projects").and_then(|v| v.as_array()) {
                    state.projects = list.iter().filter_map(|v| v.as_str()).map(PathBuf::from).collect();
                }
                if let Some(active) = value.get("active_project").and_then(|v| v.as_str()) {
                    state.active_project = Some(PathBuf::from(active));
                }
            }
        }
        state
    }

    pub fn save(&self) {
        let dir = config_dir();
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let tmp = dir.join("tui-state.json.tmp");
            if fs::write(&tmp, text).is_ok() {
                let _ = fs::rename(tmp, path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_json_without_setup_done_defaults_to_false() {
        let legacy = r#"{"projects": ["/tmp/demo"], "theme": "nord"}"#;
        let state: State = serde_json::from_str(legacy).unwrap();
        assert!(!state.setup_done);
        assert_eq!(state.theme.as_deref(), Some("nord"));
    }

    #[test]
    fn setup_done_round_trips_in_json() {
        let mut state = State::default();
        state.setup_done = true;
        state.theme = Some("dracula".into());
        let json = serde_json::to_string(&state).unwrap();
        let decoded: State = serde_json::from_str(&json).unwrap();
        assert!(decoded.setup_done);
        assert_eq!(decoded.theme.as_deref(), Some("dracula"));
    }

    #[test]
    fn legacy_json_without_sidebar_rail_and_collapsed_cards_uses_defaults() {
        let legacy = r#"{"projects": ["/tmp/demo"], "sidebar_width": 36}"#;
        let state: State = serde_json::from_str(legacy).unwrap();
        assert!(!state.sidebar_collapsed);
        assert!(state.collapsed_cards.is_empty());
        assert_eq!(state.sidebar_width, Some(36));
    }

    #[test]
    fn sidebar_collapsed_and_collapsed_cards_round_trip() {
        let mut state = State::default();
        state.sidebar_collapsed = true;
        state.collapsed_cards = vec!["projects".into(), "graph".into()];
        let json = serde_json::to_string(&state).unwrap();
        let decoded: State = serde_json::from_str(&json).unwrap();
        assert!(decoded.sidebar_collapsed);
        assert_eq!(decoded.collapsed_cards, vec!["projects", "graph"]);
    }
}
