//! Logique de l'assistant de premier lancement (étapes, sélection, aperçus et résultats),
//! séparée du dessin de l'interface.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::agents;
use crate::config::themes::Theme;
use crate::files::editor;
use crate::i18n::{self, Lang};

pub const STEP_COUNT: usize = 6;
pub const LOGO_ANIM_DURATION: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Language = 0,
    Theme = 1,
    Agents = 2,
    Editor = 3,
    Opening = 4,
    Ready = 5,
}

impl Step {
    #[cfg(test)]
    pub const ALL: [Step; STEP_COUNT] = [Step::Language, Step::Theme, Step::Agents, Step::Editor, Step::Opening, Step::Ready];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn number(self) -> usize {
        self.index() + 1
    }

    pub fn next(self) -> Option<Step> {
        match self {
            Step::Language => Some(Step::Theme),
            Step::Theme => Some(Step::Agents),
            Step::Agents => Some(Step::Editor),
            Step::Editor => Some(Step::Opening),
            Step::Opening => Some(Step::Ready),
            Step::Ready => None,
        }
    }

    pub fn prev(self) -> Option<Step> {
        match self {
            Step::Language => None,
            Step::Theme => Some(Step::Language),
            Step::Agents => Some(Step::Theme),
            Step::Editor => Some(Step::Agents),
            Step::Opening => Some(Step::Editor),
            Step::Ready => Some(Step::Opening),
        }
    }

    /// Indicateur visuel de progression : « ● ● ○ ○ ○ ».
    pub fn dots(self) -> String {
        let cur = self.index();
        (0..STEP_COUNT)
            .map(|i| if i <= cur { "●" } else { "○" })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LanguageChoice {
    En,
    Fr,
    Auto,
}

impl LanguageChoice {
    pub const ALL: [LanguageChoice; 3] = [LanguageChoice::En, LanguageChoice::Fr, LanguageChoice::Auto];

    pub fn index(self) -> usize {
        match self {
            LanguageChoice::En => 0,
            LanguageChoice::Fr => 1,
            LanguageChoice::Auto => 2,
        }
    }

    pub fn from_setting(setting: Option<&str>) -> LanguageChoice {
        match setting.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("en") => LanguageChoice::En,
            Some("fr") => LanguageChoice::Fr,
            _ => LanguageChoice::Auto,
        }
    }

    /// Valeur stockée dans `Settings.language` (`None` pour `"auto"`).
    pub fn setting_value(self) -> Option<String> {
        match self {
            LanguageChoice::En => Some("en".into()),
            LanguageChoice::Fr => Some("fr".into()),
            LanguageChoice::Auto => None,
        }
    }

    /// Littéral TOML écrit dans `config.toml`.
    pub fn toml_literal(self) -> &'static str {
        match self {
            LanguageChoice::En => "\"en\"",
            LanguageChoice::Fr => "\"fr\"",
            LanguageChoice::Auto => "\"auto\"",
        }
    }

    pub fn resolve(self, system_lang: Lang) -> Lang {
        match self {
            LanguageChoice::En => Lang::En,
            LanguageChoice::Fr => Lang::Fr,
            LanguageChoice::Auto => system_lang,
        }
    }
}

/// Nom de chaque langue dans sa propre langue (jamais traduit).
pub fn native_lang_name(lang: Lang) -> &'static str {
    match lang {
        Lang::Fr => "Français",
        Lang::En => "English",
    }
}

/// Indique si l'assistant doit s'ouvrir automatiquement au démarrage.
pub fn should_run_setup(setup_done: bool, no_setup_env: Option<&str>) -> bool {
    !setup_done && no_setup_env.is_none_or(|v| v.is_empty())
}

pub fn should_run_setup_from_env(setup_done: bool) -> bool {
    let env_val = std::env::var("SIDETTY_NO_SETUP").ok();
    should_run_setup(setup_done, env_val.as_deref())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstructionItem {
    pub label: &'static str,
    pub path: PathBuf,
    pub already_added: bool,
    pub checked: bool,
}

/// Détecte les fichiers d'instructions existants et marque ceux qui contiennent déjà le bloc.
pub fn collect_instruction_items(home: &Path) -> Vec<InstructionItem> {
    agents::existing_instruction_files(home)
        .into_iter()
        .map(|target| {
            let already_added = fs::read_to_string(&target.path)
                .map(|c| c.contains(agents::INSTRUCTIONS_START))
                .unwrap_or(false);
            InstructionItem {
                label: target.label,
                path: target.path,
                already_added,
                checked: already_added,
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeChoice {
    pub id: Option<String>,
    pub name: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SetupAction {
    Back,
    NextOrStart,
    Skip,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditorChoiceKind {
    Auto,
    Nano,
    Helix,
    Other(&'static str),
    /// Valeur actuelle de `editor` qui ne correspond à aucun autre choix (options, modèle,
    /// éditeur hors liste) : la garder telle quelle, sans réécrire `config.toml`.
    Current,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorChoice {
    pub kind: EditorChoiceKind,
    /// Commande écrite dans `config.toml` (`None` pour Automatique).
    pub command: Option<String>,
    /// Vrai si le binaire est trouvé dans le `PATH`.
    pub installed: bool,
}

/// Construit la liste des choix d'éditeur : Automatique, nano (si installé, recommandé),
/// Helix (toujours proposé), puis les éditeurs installés parmi `nvim`, `vim`, `micro`, `kak`, `emacs`.
pub fn collect_editor_choices(in_path: &dyn Fn(&str) -> bool) -> Vec<EditorChoice> {
    let mut choices = Vec::new();
    choices.push(EditorChoice {
        kind: EditorChoiceKind::Auto,
        command: None,
        installed: false,
    });
    if in_path("nano") {
        choices.push(EditorChoice {
            kind: EditorChoiceKind::Nano,
            command: Some("nano".into()),
            installed: true,
        });
    }
    let (helix_cmd, helix_installed) = if in_path("hx") {
        ("hx", true)
    } else if in_path("helix") {
        ("helix", true)
    } else {
        ("hx", false)
    };
    choices.push(EditorChoice {
        kind: EditorChoiceKind::Helix,
        command: Some(helix_cmd.into()),
        installed: helix_installed,
    });
    const OTHERS: [(&str, &str); 5] = [
        ("nvim", "Neovim"),
        ("vim", "Vim"),
        ("micro", "micro"),
        ("kak", "Kakoune"),
        ("emacs", "Emacs"),
    ];
    for (bin, label) in OTHERS {
        if in_path(bin) {
            choices.push(EditorChoice {
                kind: EditorChoiceKind::Other(label),
                command: Some(bin.into()),
                installed: true,
            });
        }
    }
    choices
}

/// Ce que donnerait aujourd'hui la résolution automatique (`$VISUAL`, `$EDITOR`, puis `nano` ou Helix).
pub fn detect_auto_editor_from_env() -> Option<String> {
    editor::resolve_from_env(None).map(|argv| argv.join(" "))
}

fn initial_editor_index(choices: &[EditorChoice], current_editor: Option<&[String]>) -> usize {
    let Some([cmd]) = current_editor else { return 0 };
    if let Some(pos) = choices.iter().position(|c| c.command.as_deref() == Some(cmd.as_str())) {
        return pos;
    }
    if matches!(cmd.as_str(), "hx" | "helix") {
        if let Some(pos) = choices.iter().position(|c| c.kind == EditorChoiceKind::Helix) {
            return pos;
        }
    }
    0
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupOutcome {
    pub language_setting: Option<String>,
    pub language_toml: &'static str,
    pub effective_lang: Lang,
    pub theme_id: Option<String>,
    pub agents_enabled: bool,
    pub instruction_files_to_write: Vec<PathBuf>,
    /// Binaire choisi pour `editor` dans `config.toml`, ou `None` pour Automatique (retire la clé).
    pub editor: Option<String>,
    /// Vrai si l'utilisateur garde sa valeur actuelle de `editor` : rien n'est réécrit.
    pub editor_keep: bool,
    /// Helix choisi mais absent : un terminal s'ouvre à la fin avec la commande d'installation tapée.
    pub install_helix: bool,
    /// Clic sur un fichier : `true` = dans l'éditeur (`path_links = "editor"`), sinon aperçu.
    pub open_in_editor: bool,
}

impl SetupOutcome {
    pub fn editor_toml(&self) -> Option<String> {
        self.editor.as_deref().map(|cmd| format!("\"{cmd}\""))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupCancel {
    pub restore_lang: Lang,
    pub restore_theme_id: Option<String>,
}

/// Liste des raccourcis essentiels affichés à la dernière étape (clés françaises à traduire).
pub fn essential_shortcuts() -> [(&'static str, &'static str); 8] {
    [
        (i18n::n_("Ctrl+Espace · Alt+Maj+X"), i18n::n_("Palette de commandes")),
        (i18n::n_("Alt+Maj+O"), i18n::n_("Ajouter un projet")),
        (i18n::n_("Alt+Maj+T"), i18n::n_("Nouveau terminal")),
        (i18n::n_("Alt+Maj+D / Alt+Maj+E"), i18n::n_("Diviser à droite / en bas")),
        (i18n::n_("Alt+Maj+G"), i18n::n_("Carte Git")),
        (i18n::n_("Alt+Maj+F"), i18n::n_("Fichiers du projet")),
        (i18n::n_("Alt+Maj+A"), i18n::n_("Carré Agents")),
        (i18n::n_("Alt+Maj+H"), i18n::n_("Aide")),
    ]
}

pub struct SetupState {
    pub first_run: bool,
    pub step: Step,
    pub system_lang: Lang,
    pub original_lang: Lang,
    pub original_theme_id: Option<String>,
    pub language_idx: usize,
    pub themes: Vec<ThemeChoice>,
    pub theme_idx: usize,
    pub theme_scroll: usize,
    pub agents_enabled: bool,
    pub instruction_items: Vec<InstructionItem>,
    pub agents_sel: usize,
    pub editor_choices: Vec<EditorChoice>,
    pub editor_idx: usize,
    pub editor_scroll: usize,
    /// Étape « Clic sur un fichier » : `true` = dans l'éditeur, `false` = aperçu à côté
    /// (réglage `path_links`). Rempli par l'appelant avec la valeur actuelle.
    pub open_in_editor: bool,
    /// sidetty téléchargera Helix à la fin s'il est choisi et absent (sinon : commande du système).
    pub helix_download: bool,
    pub auto_editor: Option<String>,
    pub distro: Option<String>,
    pub opened_at: Instant,
}

impl SetupState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        first_run: bool,
        current_lang_setting: Option<&str>,
        original_lang: Lang,
        system_lang: Lang,
        current_theme_id: Option<String>,
        current_agents: bool,
        themes_list: Vec<Theme>,
        instruction_items: Vec<InstructionItem>,
        current_editor: Option<&[String]>,
        editor_choices: Vec<EditorChoice>,
        auto_editor: Option<String>,
        distro: Option<String>,
    ) -> SetupState {
        let language_idx = if first_run {
            LanguageChoice::En.index()
        } else {
            LanguageChoice::from_setting(current_lang_setting).index()
        };

        let mut themes = Vec::with_capacity(themes_list.len() + 1);
        themes.push(ThemeChoice { id: None, name: None });
        for t in themes_list {
            themes.push(ThemeChoice { id: Some(t.id), name: Some(t.name) });
        }
        let theme_idx = current_theme_id
            .as_deref()
            .and_then(|id| themes.iter().position(|t| t.id.as_deref() == Some(id)))
            .unwrap_or(0);
        let mut editor_choices = editor_choices;
        let mut editor_idx = initial_editor_index(&editor_choices, current_editor);
        // Valeur actuelle hors liste : proposée (et présélectionnée) pour ne pas l'effacer.
        if editor_idx == 0 {
            if let Some(current) = current_editor.filter(|c| c.iter().any(|a| !a.trim().is_empty())) {
                let command = Some(editor::shell_line(current));
                editor_choices.insert(1.min(editor_choices.len()), EditorChoice { kind: EditorChoiceKind::Current, command, installed: true });
                editor_idx = 1.min(editor_choices.len() - 1);
            }
        }

        SetupState {
            first_run,
            step: Step::Language,
            system_lang,
            original_lang,
            original_theme_id: current_theme_id,
            language_idx,
            themes,
            theme_idx,
            theme_scroll: 0,
            agents_enabled: current_agents,
            instruction_items,
            agents_sel: 0,
            editor_choices,
            editor_idx,
            editor_scroll: 0,
            open_in_editor: false,
            helix_download: false,
            auto_editor,
            distro,
            opened_at: Instant::now(),
        }
    }

    pub fn language_choice(&self) -> LanguageChoice {
        LanguageChoice::ALL.get(self.language_idx).copied().unwrap_or(LanguageChoice::En)
    }

    pub fn preview_lang(&self) -> Lang {
        self.language_choice().resolve(self.system_lang)
    }

    pub fn preview_theme_id(&self) -> Option<&str> {
        self.themes.get(self.theme_idx).and_then(|t| t.id.as_deref())
    }

    pub fn selected_editor(&self) -> Option<&EditorChoice> {
        self.editor_choices.get(self.editor_idx)
    }

    pub fn selected_editor_hint(&self) -> Option<&'static str> {
        let choice = self.selected_editor()?;
        let cmd = match choice.kind {
            EditorChoiceKind::Auto => self.auto_editor.as_deref(),
            _ => choice.command.as_deref(),
        }?;
        editor::command_hint(cmd)
    }

    pub fn helix_install_needed(&self) -> bool {
        self.selected_editor()
            .is_some_and(|c| c.kind == EditorChoiceKind::Helix && !c.installed)
    }

    pub fn agents_item_count(&self) -> usize {
        if self.agents_enabled {
            1 + self.instruction_items.len()
        } else {
            1
        }
    }

    pub fn move_up(&mut self) {
        match self.step {
            Step::Language => self.language_idx = self.language_idx.saturating_sub(1),
            Step::Theme => self.theme_idx = self.theme_idx.saturating_sub(1),
            Step::Agents => self.agents_sel = self.agents_sel.saturating_sub(1),
            Step::Editor => self.editor_idx = self.editor_idx.saturating_sub(1),
            Step::Opening => self.open_in_editor = false,
            Step::Ready => {}
        }
    }

    pub fn move_down(&mut self) {
        match self.step {
            Step::Language => {
                self.language_idx = (self.language_idx + 1).min(LanguageChoice::ALL.len() - 1);
            }
            Step::Theme => {
                self.theme_idx = (self.theme_idx + 1).min(self.themes.len().saturating_sub(1));
            }
            Step::Agents => {
                let max = self.agents_item_count().saturating_sub(1);
                self.agents_sel = (self.agents_sel + 1).min(max);
            }
            Step::Editor => {
                self.editor_idx = (self.editor_idx + 1).min(self.editor_choices.len().saturating_sub(1));
            }
            Step::Opening => self.open_in_editor = true,
            Step::Ready => {}
        }
    }

    pub fn toggle_current(&mut self) {
        if self.step != Step::Agents {
            return;
        }
        if self.agents_sel == 0 {
            self.agents_enabled = !self.agents_enabled;
            if !self.agents_enabled {
                self.agents_sel = 0;
            }
        } else if let Some(item) = self.instruction_items.get_mut(self.agents_sel - 1) {
            if !item.already_added {
                item.checked = !item.checked;
            }
        }
    }

    /// Clic sur un élément de l'étape courante (sélectionne, et coche/décoche à l'étape 3).
    pub fn click_item(&mut self, idx: usize) {
        match self.step {
            Step::Language => {
                if idx < LanguageChoice::ALL.len() {
                    self.language_idx = idx;
                }
            }
            Step::Theme => {
                if idx < self.themes.len() {
                    self.theme_idx = idx;
                }
            }
            Step::Agents => {
                if idx < self.agents_item_count() {
                    self.agents_sel = idx;
                    self.toggle_current();
                }
            }
            Step::Editor => {
                if idx < self.editor_choices.len() {
                    self.editor_idx = idx;
                }
            }
            Step::Opening => {
                if idx < 2 {
                    self.open_in_editor = idx == 1;
                }
            }
            Step::Ready => {}
        }
    }

    pub fn back(&mut self) -> bool {
        if let Some(prev) = self.step.prev() {
            self.step = prev;
            true
        } else {
            false
        }
    }

    /// Passe à l'étape suivante, ou renvoie le résultat final depuis la dernière étape.
    pub fn next(&mut self) -> Option<SetupOutcome> {
        if let Some(next) = self.step.next() {
            self.step = next;
            None
        } else {
            Some(self.finish())
        }
    }

    pub fn finish(&self) -> SetupOutcome {
        let lang = self.language_choice();
        let instruction_files_to_write = if self.agents_enabled {
            self.instruction_items
                .iter()
                .filter(|it| it.checked && !it.already_added)
                .map(|it| it.path.clone())
                .collect()
        } else {
            Vec::new()
        };
        let selected = self.selected_editor();
        let editor_keep = selected.is_some_and(|c| c.kind == EditorChoiceKind::Current);
        let editor = if editor_keep { None } else { selected.and_then(|c| c.command.clone()) };
        SetupOutcome {
            language_setting: lang.setting_value(),
            language_toml: lang.toml_literal(),
            effective_lang: lang.resolve(self.system_lang),
            theme_id: self.preview_theme_id().map(String::from),
            agents_enabled: self.agents_enabled,
            instruction_files_to_write,
            editor,
            editor_keep,
            install_helix: self.helix_install_needed(),
            open_in_editor: self.open_in_editor,
        }
    }

    pub fn cancel(&self) -> SetupCancel {
        SetupCancel {
            restore_lang: self.original_lang,
            restore_theme_id: self.original_theme_id.clone(),
        }
    }

    pub fn is_logo_animating(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.opened_at) < LOGO_ANIM_DURATION
    }

    pub fn logo_progress(&self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.opened_at).as_secs_f32() / LOGO_ANIM_DURATION.as_secs_f32()).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::themes;

    fn sample_state(first_run: bool, items: Vec<InstructionItem>) -> SetupState {
        let choices = collect_editor_choices(&|p| matches!(p, "nvim" | "nano"));
        SetupState::new(
            first_run,
            Some("fr"),
            Lang::Fr,
            Lang::Fr,
            Some("nord".into()),
            true,
            themes::all(),
            items,
            None,
            choices,
            Some("nvim".into()),
            Some("ubuntu".into()),
        )
    }

    #[test]
    fn should_run_setup_conditions() {
        assert!(should_run_setup(false, None));
        assert!(should_run_setup(false, Some("")));
        assert!(!should_run_setup(true, None));
        assert!(!should_run_setup(false, Some("1")));
        assert!(!should_run_setup(true, Some("1")));
    }

    #[test]
    fn initial_language_differs_between_first_run_and_relaunch() {
        let first = sample_state(true, vec![]);
        assert_eq!(first.language_choice(), LanguageChoice::En);
        assert_eq!(first.preview_lang(), Lang::En);

        let relaunch = sample_state(false, vec![]);
        assert_eq!(relaunch.language_choice(), LanguageChoice::Fr);
        assert_eq!(relaunch.preview_lang(), Lang::Fr);

        let relaunch_auto = SetupState::new(
            false,
            None,
            Lang::En,
            Lang::Fr,
            None,
            true,
            themes::all(),
            vec![],
            None,
            collect_editor_choices(&|_| false),
            None,
            None,
        );
        assert_eq!(relaunch_auto.language_choice(), LanguageChoice::Auto);
        assert_eq!(relaunch_auto.preview_lang(), Lang::Fr);
    }

    #[test]
    fn step_navigation_and_back_noop_on_step_one() {
        let mut s = sample_state(true, vec![]);
        assert_eq!(s.step, Step::Language);
        assert_eq!(s.step.dots(), "● ○ ○ ○ ○ ○");
        assert!(!s.back());
        assert_eq!(s.step, Step::Language);

        assert!(s.next().is_none());
        assert_eq!(s.step, Step::Theme);
        assert_eq!(s.step.dots(), "● ● ○ ○ ○ ○");

        assert!(s.next().is_none());
        assert_eq!(s.step, Step::Agents);
        assert_eq!(s.step.dots(), "● ● ● ○ ○ ○");

        assert!(s.next().is_none());
        assert_eq!(s.step, Step::Editor);
        assert_eq!(s.step.dots(), "● ● ● ● ○ ○");

        assert!(s.next().is_none());
        assert_eq!(s.step, Step::Opening);
        assert_eq!(s.step.dots(), "● ● ● ● ● ○");

        assert!(s.next().is_none());
        assert_eq!(s.step, Step::Ready);
        assert_eq!(s.step.dots(), "● ● ● ● ● ●");

        assert!(s.back());
        assert_eq!(s.step, Step::Opening);
        assert!(s.back());
        assert_eq!(s.step, Step::Editor);
        assert!(s.back());
        assert_eq!(s.step, Step::Agents);
        assert!(s.next().is_none()); // Editor
        assert!(s.next().is_none()); // Opening
        s.move_down(); // Dans l'éditeur
        assert!(s.open_in_editor);
        s.move_up(); // Aperçu
        assert!(!s.open_in_editor);
        s.click_item(1);
        assert!(s.open_in_editor);
        assert!(s.next().is_none()); // Ready
        let outcome = s.next().expect("dernière étape doit renvoyer SetupOutcome");
        assert_eq!(outcome.language_toml, "\"en\"");
        assert_eq!(outcome.editor, None);
        assert!(outcome.open_in_editor);
    }

    #[test]
    fn editor_choices_order_and_helix_detection() {
        // Aucun éditeur : seulement Automatique + Helix (absent → "hx").
        let empty = collect_editor_choices(&|_| false);
        assert_eq!(empty.len(), 2);
        assert_eq!(empty[0].kind, EditorChoiceKind::Auto);
        assert_eq!(empty[0].command, None);
        assert_eq!(empty[1].kind, EditorChoiceKind::Helix);
        assert_eq!(empty[1].command.as_deref(), Some("hx"));
        assert!(!empty[1].installed);

        // Nom Arch (`helix`) + nano + quelques éditeurs installés : nano prioritaire avant Helix.
        let arch = collect_editor_choices(&|p| matches!(p, "helix" | "nano" | "nvim" | "micro"));
        let cmds: Vec<Option<&str>> = arch.iter().map(|c| c.command.as_deref()).collect();
        assert_eq!(cmds, vec![None, Some("nano"), Some("helix"), Some("nvim"), Some("micro")]);
        assert_eq!(arch[1].kind, EditorChoiceKind::Nano);
        assert!(arch[1].installed);
        assert_eq!(arch[2].kind, EditorChoiceKind::Helix);
        assert!(arch[2].installed);

        // `hx` prioritaire sur `helix` si les deux existent (sans nano).
        let both = collect_editor_choices(&|p| matches!(p, "hx" | "helix" | "vim" | "kak" | "emacs"));
        let cmds: Vec<Option<&str>> = both.iter().map(|c| c.command.as_deref()).collect();
        assert_eq!(cmds, vec![None, Some("hx"), Some("vim"), Some("kak"), Some("emacs")]);
        assert!(both[1].installed);

        // Guide de commandes adapté à l'éditeur sélectionné (y compris Automatique).
        let mut s = SetupState::new(
            false,
            Some("fr"),
            Lang::Fr,
            Lang::Fr,
            None,
            true,
            themes::all(),
            vec![],
            None,
            arch,
            Some("nano".into()),
            Some("arch".into()),
        );
        assert!(s.selected_editor_hint().is_some_and(|h| h.contains("Ctrl+S")));
        s.editor_idx = 2; // Helix
        assert!(s.selected_editor_hint().is_some_and(|h| h.contains(":wq")));
    }

    #[test]
    fn custom_editor_value_is_kept_not_erased() {
        let choices = collect_editor_choices(&|p| p == "hx");
        for current in [vec!["hx".to_string(), "--vsplit".to_string()], vec!["code".to_string()], vec!["hx".to_string(), "{file}:{line}".to_string()]] {
            let s = SetupState::new(false, Some("fr"), Lang::Fr, Lang::Fr, None, true, Vec::new(), Vec::new(), Some(current.as_slice()), choices.clone(), None, None);
            assert_eq!(s.editor_choices[1].kind, EditorChoiceKind::Current, "{current:?}");
            assert_eq!(s.editor_idx, 1, "{current:?}");
            let out = s.finish();
            assert!(out.editor_keep, "{current:?}");
            assert_eq!(out.editor, None);
        }
        // Valeur reconnue ou absente : pas de choix « actuel ».
        for current in [Some(vec!["hx".to_string()]), None] {
            let s = SetupState::new(false, Some("fr"), Lang::Fr, Lang::Fr, None, true, Vec::new(), Vec::new(), current.as_deref(), choices.clone(), None, None);
            assert!(s.editor_choices.iter().all(|c| c.kind != EditorChoiceKind::Current));
            assert!(!s.finish().editor_keep);
        }
    }

    #[test]
    fn editor_preselection_and_outcome_values() {
        let choices = collect_editor_choices(&|p| matches!(p, "helix" | "nvim" | "vim"));
        let make = |cur: Option<&[String]>, ch: Vec<EditorChoice>| {
            SetupState::new(false, Some("fr"), Lang::Fr, Lang::Fr, None, true, themes::all(), vec![], cur, ch, None, Some("arch".into()))
        };

        // Aucun réglage → Automatique.
        let s = make(None, choices.clone());
        assert_eq!(s.editor_idx, 0);
        assert_eq!(s.finish().editor, None);
        assert_eq!(s.finish().editor_toml(), None);

        // Valeur correspondant à un éditeur installé → présélectionné.
        let nvim = vec!["nvim".to_string()];
        let s = make(Some(&nvim), choices.clone());
        assert_eq!(s.editor_idx, 2);
        assert_eq!(s.finish().editor.as_deref(), Some("nvim"));
        assert_eq!(s.finish().editor_toml().as_deref(), Some("\"nvim\""));

        // Helix trouvé sous le nom `helix` : `editor = "hx"` ou `editor = "helix"` présélectionne Helix
        // et écrit le binaire réellement trouvé (`helix`).
        let hx = vec!["hx".to_string()];
        let s = make(Some(&hx), choices.clone());
        assert_eq!(s.editor_idx, 1);
        assert!(!s.helix_install_needed());
        assert_eq!(s.finish().editor.as_deref(), Some("helix"));
        assert_eq!(s.finish().editor_toml().as_deref(), Some("\"helix\""));

        // Helix absent : choix disponible, `helix_install_needed()` vrai, écrit `hx`.
        let no_hx = collect_editor_choices(&|p| p == "vim");
        let mut s = make(None, no_hx);
        s.step = Step::Editor;
        assert!(!s.helix_install_needed());
        s.move_down(); // Helix (absent)
        assert_eq!(s.editor_idx, 1);
        assert!(s.helix_install_needed());
        assert_eq!(s.finish().editor.as_deref(), Some("hx"));
        assert_eq!(s.finish().editor_toml().as_deref(), Some("\"hx\""));
        assert!(s.finish().install_helix, "le terminal d'installation s'ouvre à la fin");
        s.move_down(); // vim
        assert!(!s.helix_install_needed());
        assert_eq!(s.finish().editor.as_deref(), Some("vim"));
        assert!(!s.finish().install_helix);
        s.click_item(0); // retour sur Automatique
        assert_eq!(s.finish().editor, None);

        // Valeur absente de la liste (éditeur non installé ou commande avec options) → choix
        // « Garder la valeur actuelle » présélectionné, qui ne réécrit rien.
        let custom = vec!["hx".to_string(), "--vsplit".to_string()];
        let s = make(Some(&custom), choices.clone());
        assert_eq!((s.editor_idx, s.editor_choices[1].kind.clone()), (1, EditorChoiceKind::Current));
        assert!(s.finish().editor_keep);
        let missing = vec!["nano".to_string()];
        let s = make(Some(&missing), choices);
        assert_eq!((s.editor_idx, s.editor_choices[1].kind.clone()), (1, EditorChoiceKind::Current));
        assert_eq!(s.editor_choices[1].command.as_deref(), Some("nano"));
    }

    #[test]
    fn cancel_restores_original_language_and_theme() {
        let mut s = sample_state(true, vec![]);
        // Change la langue en auto (→ Fr) puis en Fr, et change de thème.
        s.move_down(); // Fr
        assert_eq!(s.preview_lang(), Lang::Fr);
        s.next();
        s.click_item(0); // Système
        assert_eq!(s.preview_theme_id(), None);

        let cancel = s.cancel();
        assert_eq!(cancel.restore_lang, Lang::Fr);
        assert_eq!(cancel.restore_theme_id.as_deref(), Some("nord"));
    }

    #[test]
    fn locked_instruction_file_cannot_be_toggled_or_written() {
        let items = vec![
            InstructionItem {
                label: "Claude Code",
                path: PathBuf::from("/tmp/CLAUDE.md"),
                already_added: true,
                checked: true,
            },
            InstructionItem {
                label: "Codex",
                path: PathBuf::from("/tmp/AGENTS.md"),
                already_added: false,
                checked: false,
            },
        ];
        let mut s = sample_state(true, items);
        s.next(); // Theme
        s.next(); // Agents
        assert_eq!(s.agents_item_count(), 3);

        // Tente de décocher le fichier déjà ajouté (index 1) : doit rester coché.
        s.click_item(1);
        assert!(s.instruction_items[0].checked);
        assert!(s.instruction_items[0].already_added);

        // Coche Codex (index 2).
        s.click_item(2);
        assert!(s.instruction_items[1].checked);

        s.next(); // Editor
        s.next(); // Opening
        s.next(); // Ready
        let outcome = s.next().unwrap();
        assert_eq!(outcome.instruction_files_to_write, vec![PathBuf::from("/tmp/AGENTS.md")]);
        assert!(outcome.agents_enabled);

        // Désactiver le carré Agents empêche l'écriture des instructions.
        s.back(); // Opening
        s.back(); // Editor
        s.back(); // Agents
        s.click_item(0);
        assert!(!s.agents_enabled);
        assert_eq!(s.agents_item_count(), 1);
        s.next(); // Editor
        s.next(); // Opening
        s.next(); // Ready
        let outcome2 = s.next().unwrap();
        assert!(!outcome2.agents_enabled);
        assert!(outcome2.instruction_files_to_write.is_empty());
    }

    #[test]
    fn collect_instruction_items_detects_existing_and_already_added() {
        let tmp = std::env::temp_dir().join(format!("sidetty-setup-instr-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join(".claude")).unwrap();
        fs::create_dir_all(tmp.join(".codex")).unwrap();
        fs::write(tmp.join(".claude/CLAUDE.md"), format!("# Rules\n\n{}\n", agents::INSTRUCTIONS_TEXT)).unwrap();
        fs::write(tmp.join(".codex/AGENTS.md"), "# Existing instructions\n").unwrap();

        let items = collect_instruction_items(&tmp);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].label, "Claude Code");
        assert!(items[0].already_added);
        assert!(items[0].checked);
        assert_eq!(items[1].label, "Codex");
        assert!(!items[1].already_added);
        assert!(!items[1].checked);

        let _ = fs::remove_dir_all(&tmp);
    }
}
