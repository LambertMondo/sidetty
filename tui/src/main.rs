//! Sidetty : projets, arbre git et terminaux intégrés.
//!
//! Sur un bureau Linux (Wayland/X11, hors SSH), s'ouvre dans sa propre fenêtre
//! graphique native sans barre de titre ; en SSH, en console Linux ou avec `--tty`,
//! tourne directement dans le terminal courant.

mod agent_cli;
mod agents;
mod app;
mod config;
mod diff;
mod diff_view;
mod editor;
mod files;
mod fuzzy;
mod git;
mod graph;
mod highlight;
mod i18n;
mod keys;
mod launch;
mod layout;
mod links;
mod logo;
mod markdown;
mod nested;
mod pane;
mod project_menu;
mod search;
mod setup;
mod state;
mod themes;
mod ui;
mod update;
mod util;
#[cfg(feature = "window")]
mod window;
mod worktree;

use std::io::stdout;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste, EnableFocusChange,
    EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;

use app::{App, AppEvent};
use config::Settings;
#[cfg(feature = "window")]
use launch::{CallerContext, DetachOutcome};
use launch::RunMode;

const FRAME: Duration = Duration::from_millis(16);
const IDLE_TICK: Duration = Duration::from_millis(250);

const USAGE: &str = i18n::n_("sidetty-tui — projets, arbre git et terminaux intégrés (fenêtre borderless ou terminal)\n\n\
Usage : sidetty-tui [OPTIONS] [DOSSIER…]\n\n\
Options :\n  \
-w, --window          Ouvre dans sa propre fenêtre native sans barre de titre\n  \
-t, --tty             Force le mode terminal classique dans le terminal courant\n  \
-k, --keep-terminal   Garde le terminal appelant ouvert lors du lancement en fenêtre\n  \
-f, --foreground      Reste attaché au processus appelant (sans détachement)\n      \
--replace-terminal Ferme le shell appelant dès que la fenêtre est prête\n  \
-h, --help            Affiche cette aide\n  \
-V, --version         Affiche la version\n\n\
Sous-commandes :\n  \
agent …               Suit un outil en arrière-plan dans le panneau Agents\n  \
shell-init [SHELL]    Affiche une fonction shell optionnelle (bash, zsh, fish)\n\n\
Sans option : fenêtre borderless automatique sur bureau Linux (hors SSH), sinon terminal.\n\
Dans l'application : Ctrl+Espace ou Alt+Maj+X ouvre la palette, Alt+Maj+H l'aide, F11 plein écran.");

fn main() -> std::io::Result<()> {
    let env = |k: &str| std::env::var(k).ok();
    i18n::init(i18n::detect(None, env));
    let (settings, config_warning) = config::load();
    i18n::init(i18n::detect(settings.language.as_deref(), env));

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("agent") {
        // Traité avant `-h/--help`, avant `scrub_environment()` et sans initialiser le terminal :
        // l'environnement de la commande enveloppée reste intact.
        std::process::exit(agent_cli::run(&args[1..]));
    }

    let opts = match launch::parse_args(&args) {
        Ok(o) => o,
        Err(msg) => {
            eprintln!("sidetty-tui : {msg}");
            std::process::exit(2);
        }
    };

    if let Some(shell) = opts.shell_init.as_deref() {
        print!("{}", launch::shell_init_snippet(shell));
        return Ok(());
    }
    if opts.show_help {
        println!("{}", i18n::tr(USAGE));
        return Ok(());
    }
    if opts.show_version {
        println!("sidetty-tui {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    // Lancé depuis un terminal de sidetty, sans `--window`/`--tty`, là où il ouvrirait sa propre
    // fenêtre : l'instance hôte demande s'il faut plutôt le lancer dans ce terminal.
    #[cfg(feature = "window")]
    let mut opts = opts;
    #[cfg(feature = "window")]
    if opts.mode == RunMode::Auto && !opts.foreground && opts.ready_fd.is_none() && launch::has_local_display() {
        if let Some(socket) = std::env::var_os(nested::ENV_VAR).filter(|v| !v.is_empty()) {
            let cwd = std::env::current_dir().unwrap_or_else(|_| util::home_dir());
            let dirs = nested::requested_dirs(&opts.dirs, &cwd);
            let wait = || eprintln!("{}", i18n::tr("sidetty : choisis dans sidetty où le lancer…"));
            match nested::ask(std::path::Path::new(&socket), &dirs, wait) {
                Some(nested::Choice::Here) => opts.mode = RunMode::Tty,
                Some(nested::Choice::Cancel) => {
                    eprintln!("{}", i18n::tr("sidetty : annulé."));
                    return Ok(());
                }
                Some(nested::Choice::Window) | None => {}
            }
        }
    }

    // Détecté AVANT `scrub_environment()` pour savoir si on tourne dans un shell autonome,
    // dans un IDE, tmux ou Sidetty lui-même.
    #[cfg(feature = "window")]
    let caller = CallerContext::detect();

    #[cfg(feature = "window")]
    {
        let want_window = match opts.mode {
            RunMode::Window => true,
            RunMode::Tty => false,
            RunMode::Auto => launch::has_local_display(),
        };
        if want_window {
            // Avant d'ouvrir la fenêtre : le bureau doit déjà connaître son entrée `.desktop`
            // pour lui donner l'icône de sidetty.
            window::desktop::install();
            if !opts.foreground && caller.is_tty {
                match launch::spawn_detached_window(&opts.dirs, caller, opts.close_terminal) {
                    DetachOutcome::Launched { close_parent } => {
                        if close_parent {
                            launch::close_calling_shell(caller.ppid);
                        }
                        return Ok(());
                    }
                    DetachOutcome::Failed(err) => {
                        if opts.mode == RunMode::Window {
                            eprintln!("sidetty-tui : impossible d'ouvrir la fenêtre ({err})");
                            std::process::exit(1);
                        }
                        // En mode Auto, repli transparent sur le terminal courant.
                    }
                }
            } else {
                util::scrub_environment();
                return window::run(opts.dirs, settings, config_warning, opts.ready_fd);
            }
        }
    }

    #[cfg(not(feature = "window"))]
    if opts.mode == RunMode::Window {
        eprintln!("sidetty-tui : ce binaire a été compilé sans la fonctionnalité « window ».");
        std::process::exit(1);
    }

    util::scrub_environment();
    run_tty(opts.dirs, settings, config_warning)
}

fn run_tty(dirs: Vec<PathBuf>, settings: Settings, config_warning: Option<String>) -> std::io::Result<()> {
    let mut terminal = ratatui::init();
    if let Err(e) = execute!(stdout(), EnableMouseCapture, EnableBracketedPaste, EnableFocusChange) {
        ratatui::restore();
        return Err(e);
    }
    // Protocole clavier de kitty (distingue Maj+Entrée d'Entrée), avant le fil de lecture.
    let enhanced_keys = matches!(ratatui::crossterm::terminal::supports_keyboard_enhancement(), Ok(true))
        && execute!(stdout(), PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)).is_ok();
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if enhanced_keys {
            let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
        }
        let _ = execute!(
            stdout(),
            SetCursorStyle::DefaultUserShape,
            DisableMouseCapture,
            DisableBracketedPaste,
            DisableFocusChange
        );
        previous_hook(info);
    }));

    let (tx, rx) = mpsc::channel();
    {
        let tx = tx.clone();
        thread::spawn(move || loop {
            match event::read() {
                Ok(ev) => {
                    if tx.send(AppEvent::Input(ev)).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    let _ = tx.send(AppEvent::InputClosed);
                    break;
                }
            }
        });
    }

    let mut app = App::new(tx, dirs, settings, config_warning);
    app.enhanced_keys = enhanced_keys;
    let mut applied_cursor = SetCursorStyle::DefaultUserShape;
    let mut last_draw: Option<Instant> = None;
    let result = loop {
        // Attente : jusqu'à la prochaine image si l'écran doit être redessiné,
        // sinon un « tick » lent (rafraîchissements git, pastilles).
        let timeout = if app.dirty {
            last_draw.map(|t| FRAME.saturating_sub(t.elapsed())).unwrap_or(Duration::ZERO)
        } else {
            IDLE_TICK
        };
        match rx.recv_timeout(timeout) {
            Ok(ev) => app.handle(ev),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break Ok(()),
        }
        while let Ok(ev) = rx.try_recv() {
            app.handle(ev);
        }
        app.tick();
        if app.quit {
            break Ok(());
        }
        if app.dirty && last_draw.is_none_or(|t| t.elapsed() >= FRAME) {
            if let Err(e) = terminal.draw(|f| app.render(f)) {
                break Err(e);
            }
            let wanted_cursor = app.cursor_style();
            if wanted_cursor != applied_cursor {
                if let Err(e) = execute!(stdout(), wanted_cursor) {
                    break Err(e);
                }
                applied_cursor = wanted_cursor;
            }
            app.dirty = false;
            last_draw = Some(Instant::now());
        }
    };

    app.shutdown();
    if enhanced_keys {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(
        stdout(),
        SetCursorStyle::DefaultUserShape,
        DisableMouseCapture,
        DisableBracketedPaste,
        DisableFocusChange
    );
    ratatui::restore();
    result
}
