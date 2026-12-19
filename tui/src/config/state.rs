//! État persistant de la version terminal (liste des projets, préférences d'affichage).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

use crate::terminal::layout::{Dir, Node, UNIT};
use crate::terminal::pane::PaneId;
use crate::util::config_dir;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SplitDir {
    Horizontal,
    Vertical,
}

impl From<Dir> for SplitDir {
    fn from(dir: Dir) -> Self {
        match dir {
            Dir::Horizontal => SplitDir::Horizontal,
            Dir::Vertical => SplitDir::Vertical,
        }
    }
}

impl From<SplitDir> for Dir {
    fn from(dir: SplitDir) -> Self {
        match dir {
            SplitDir::Horizontal => Dir::Horizontal,
            SplitDir::Vertical => Dir::Vertical,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SessionNode {
    Pane {
        cwd: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        program: Option<String>,
    },
    Split {
        dir: SplitDir,
        #[serde(default)]
        weights: Vec<u32>,
        #[serde(default)]
        children: Vec<SessionNode>,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SessionTab {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub root: SessionNode,
    #[serde(default)]
    pub active_pane: usize,
    #[serde(default)]
    pub zoomed: bool,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<SessionTab>,
    pub active_tab: usize,
}

/// Tolère une session corrompue sans faire échouer la lecture du reste de `tui-state.json`.
fn deserialize_sessions<'de, D>(deserializer: D) -> Result<HashMap<String, Session>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = serde_json::Value::deserialize(deserializer)?;
    let Some(map) = raw.as_object() else {
        return Ok(HashMap::new());
    };
    let mut out = HashMap::new();
    for (k, v) in map {
        if let Ok(session) = serde_json::from_value::<Session>(v.clone()) {
            out.insert(k.clone(), session);
        }
    }
    Ok(out)
}

/// Commande à préremplir (sans Entrée) selon le programme au premier plan mémorisé.
pub fn initial_command_for_program(program: Option<&str>) -> Option<&'static str> {
    if program == Some("claude") {
        Some("claude --continue")
    } else {
        None
    }
}

/// Capture un arbre `Node` sous forme sérialisable en interrogeant chaque panneau.
pub fn snapshot_node<F>(node: &Node, inspect: &F) -> SessionNode
where
    F: Fn(PaneId) -> (PathBuf, Option<String>),
{
    match node {
        Node::Leaf(id) => {
            let (cwd, program) = inspect(*id);
            SessionNode::Pane { cwd, program }
        }
        Node::Split { dir, children, weights } => SessionNode::Split {
            dir: (*dir).into(),
            weights: weights.clone(),
            children: children.iter().map(|c| snapshot_node(c, inspect)).collect(),
        },
    }
}

/// Reconstruit un arbre `Node` et l'ordre de ses feuilles à partir d'une session,
/// en appelant `spawn(cwd, program)` pour chaque terminal.
pub fn rebuild_node<F>(node: &SessionNode, spawn: &mut F) -> Option<(Node, Vec<PaneId>)>
where
    F: FnMut(&Path, Option<&str>) -> Option<PaneId>,
{
    let mut leaves = Vec::new();
    let built = rebuild_node_inner(node, spawn, &mut leaves)?;
    if leaves.is_empty() {
        return None;
    }
    Some((built, leaves))
}

fn rebuild_node_inner<F>(node: &SessionNode, spawn: &mut F, leaves: &mut Vec<PaneId>) -> Option<Node>
where
    F: FnMut(&Path, Option<&str>) -> Option<PaneId>,
{
    match node {
        SessionNode::Pane { cwd, program } => {
            let id = spawn(cwd.as_path(), program.as_deref())?;
            leaves.push(id);
            Some(Node::Leaf(id))
        }
        SessionNode::Split { dir, weights, children } => {
            if children.is_empty() {
                return None;
            }
            let mut built_children = Vec::with_capacity(children.len());
            let mut built_weights = Vec::with_capacity(children.len());
            for (i, child) in children.iter().enumerate() {
                if let Some(c) = rebuild_node_inner(child, spawn, leaves) {
                    let w = weights.get(i).copied().filter(|&w| w > 0).unwrap_or(UNIT);
                    built_children.push(c);
                    built_weights.push(w);
                }
            }
            match built_children.len() {
                0 => None,
                1 => Some(built_children.pop().unwrap()),
                _ => Some(Node::Split {
                    dir: (*dir).into(),
                    children: built_children,
                    weights: built_weights,
                }),
            }
        }
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct State {
    pub projects: Vec<PathBuf>,
    pub active_project: Option<PathBuf>,
    pub sidebar_width: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projects_height: Option<u16>,
    pub graph_all_branches: Option<bool>,
    pub theme: Option<String>,
    pub graph_height: Option<u16>,
    pub viewer_width: Option<u16>,
    pub setup_done: bool,
    pub sidebar_collapsed: bool,
    pub collapsed_cards: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_size: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_maximized: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_scale: Option<f32>,
    #[serde(default, deserialize_with = "deserialize_sessions")]
    pub sessions: HashMap<String, Session>,
    /// Worktrees retirés de la liste par l'utilisateur : ils ne sont plus ajoutés automatiquement.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_worktrees: Vec<PathBuf>,
    /// Dépôts dont la ligne « worktrees (n) » est dépliée dans la liste des projets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expanded_worktrees: Vec<PathBuf>,
    /// Dépôts dont la ligne « branches (n) » est dépliée dans la liste des projets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expanded_branches: Vec<PathBuf>,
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
            let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp = dir.join(format!(".tui-state-{}-{seq}.tmp", std::process::id()));
            if fs::write(&tmp, text).is_ok() {
                if fs::rename(&tmp, path()).is_err() {
                    let _ = fs::remove_file(&tmp);
                }
            } else {
                let _ = fs::remove_file(&tmp);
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
        assert_eq!(state.projects_height, None);
    }

    #[test]
    fn sidebar_collapsed_and_collapsed_cards_round_trip() {
        let mut state = State::default();
        state.sidebar_collapsed = true;
        state.projects_height = Some(14);
        state.collapsed_cards = vec!["projects".into(), "graph".into()];
        let json = serde_json::to_string(&state).unwrap();
        let decoded: State = serde_json::from_str(&json).unwrap();
        assert!(decoded.sidebar_collapsed);
        assert_eq!(decoded.projects_height, Some(14));
        assert_eq!(decoded.collapsed_cards, vec!["projects", "graph"]);
    }

    #[test]
    fn session_round_trips_in_json() {
        let mut state = State::default();
        let session = Session {
            active_tab: 1,
            tabs: vec![
                SessionTab {
                    name: Some("Serveur".into()),
                    active_pane: 0,
                    zoomed: false,
                    root: SessionNode::Pane { cwd: PathBuf::from("/tmp/app/api"), program: Some("claude".into()) },
                },
                SessionTab {
                    name: None,
                    active_pane: 2,
                    zoomed: true,
                    root: SessionNode::Split {
                        dir: SplitDir::Horizontal,
                        weights: vec![1200, 800],
                        children: vec![
                            SessionNode::Pane { cwd: PathBuf::from("/tmp/app"), program: None },
                            SessionNode::Split {
                                dir: SplitDir::Vertical,
                                weights: vec![600, 1400],
                                children: vec![
                                    SessionNode::Pane { cwd: PathBuf::from("/tmp/app/web"), program: Some("npm".into()) },
                                    SessionNode::Pane { cwd: PathBuf::from("/tmp/app/db"), program: None },
                                ],
                            },
                        ],
                    },
                },
            ],
        };
        state.sessions.insert("/tmp/app".into(), session.clone());
        let json = serde_json::to_string_pretty(&state).unwrap();
        let decoded: State = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.sessions.get("/tmp/app"), Some(&session));
    }

    #[test]
    fn corrupted_or_missing_sessions_fall_back_gracefully() {
        let legacy: State = serde_json::from_str(r#"{"projects": ["/tmp/demo"]}"#).unwrap();
        assert!(legacy.sessions.is_empty());

        let bad_map: State = serde_json::from_str(r#"{"projects": ["/tmp/demo"], "sessions": "corrompu"}"#).unwrap();
        assert_eq!(bad_map.projects, vec![PathBuf::from("/tmp/demo")]);
        assert!(bad_map.sessions.is_empty());

        // Une entrée corrompue est ignorée sans invalider l'autre projet ni le reste de l'état.
        let mixed = r#"{
            "projects": ["/tmp/ok", "/tmp/bad"],
            "sessions": {
                "/tmp/bad": {"tabs": [{"root": {"kind": "inconnu"}}]},
                "/tmp/ok": {"active_tab": 0, "tabs": [{"root": {"kind": "pane", "cwd": "/tmp/ok"}}]}
            }
        }"#;
        let decoded: State = serde_json::from_str(mixed).unwrap();
        assert!(!decoded.sessions.contains_key("/tmp/bad"));
        assert!(decoded.sessions.contains_key("/tmp/ok"));
    }

    #[test]
    fn rebuild_node_restores_multilevel_tree_and_weights() {
        let spec = SessionNode::Split {
            dir: SplitDir::Horizontal,
            weights: vec![1300, 700],
            children: vec![
                SessionNode::Pane { cwd: PathBuf::from("/tmp/a"), program: Some("claude".into()) },
                SessionNode::Split {
                    dir: SplitDir::Vertical,
                    weights: vec![400, 600],
                    children: vec![
                        SessionNode::Pane { cwd: PathBuf::from("/tmp/b"), program: None },
                        SessionNode::Pane { cwd: PathBuf::from("/tmp/c"), program: Some("vim".into()) },
                    ],
                },
            ],
        };
        let mut next_id = 10u64;
        let mut spawned: Vec<(PathBuf, Option<String>)> = Vec::new();
        let (node, leaves) = rebuild_node(&spec, &mut |cwd, prog| {
            let id = next_id;
            next_id += 1;
            spawned.push((cwd.to_path_buf(), prog.map(String::from)));
            Some(id)
        })
        .unwrap();

        assert_eq!(leaves, vec![10, 11, 12]);
        assert_eq!(
            spawned,
            vec![
                (PathBuf::from("/tmp/a"), Some("claude".into())),
                (PathBuf::from("/tmp/b"), None),
                (PathBuf::from("/tmp/c"), Some("vim".into())),
            ]
        );
        match &node {
            Node::Split { dir, weights, children } => {
                assert_eq!(*dir, Dir::Horizontal);
                assert_eq!(weights, &vec![1300, 700]);
                assert_eq!(children.len(), 2);
                match &children[1] {
                    Node::Split { dir: d2, weights: w2, children: c2 } => {
                        assert_eq!(*d2, Dir::Vertical);
                        assert_eq!(w2, &vec![400, 600]);
                        assert_eq!(c2.len(), 2);
                    }
                    _ => panic!("sous-division verticale attendue"),
                }
            }
            _ => panic!("division horizontale attendue"),
        }

        // Aller-retour avec snapshot_node.
        let snap = snapshot_node(&node, &|id| match id {
            10 => (PathBuf::from("/tmp/a"), Some("claude".into())),
            11 => (PathBuf::from("/tmp/b"), None),
            _ => (PathBuf::from("/tmp/c"), Some("vim".into())),
        });
        assert_eq!(snap, spec);

        // Division vide : échec propre.
        let empty = SessionNode::Split { dir: SplitDir::Horizontal, weights: vec![], children: vec![] };
        assert!(rebuild_node(&empty, &mut |_, _| Some(1)).is_none());

        // Poids manquant ou nul : repli sur UNIT.
        let zero_w = SessionNode::Split {
            dir: SplitDir::Horizontal,
            weights: vec![0],
            children: vec![
                SessionNode::Pane { cwd: PathBuf::from("/tmp/a"), program: None },
                SessionNode::Pane { cwd: PathBuf::from("/tmp/b"), program: None },
            ],
        };
        let (rebuilt, _) = rebuild_node(&zero_w, &mut |_, _| {
            let id = next_id;
            next_id += 1;
            Some(id)
        })
        .unwrap();
        if let Node::Split { weights, .. } = rebuilt {
            assert_eq!(weights, vec![UNIT, UNIT]);
        } else {
            panic!("division attendue");
        }
    }

    #[test]
    fn initial_command_prefills_only_claude() {
        assert_eq!(initial_command_for_program(Some("claude")), Some("claude --continue"));
        assert_eq!(initial_command_for_program(Some("vim")), None);
        assert_eq!(initial_command_for_program(None), None);
    }
}
