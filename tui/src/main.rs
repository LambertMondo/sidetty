//! Sidetty dans le terminal : projets, arbre git et terminaux intégrés,
//! sans fenêtre graphique.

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
mod highlight;
mod graph;
mod i18n;
mod keys;
mod layout;
mod links;
mod logo;
mod markdown;
mod pane;
mod project_menu;
mod search;
mod setup;
mod state;
mod themes;
mod ui;
mod util;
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

const FRAME: Duration = Duration::from_millis(16);
const IDLE_TICK: Duration = Duration::from_millis(250);

const USAGE: &str = i18n::n_("sidetty-tui — projets, arbre git et terminaux intégrés, dans le terminal\n\n\
Usage : sidetty-tui [DOSSIER…]\n\n\
Sans argument, le dossier courant devient le projet actif (tes autres projets restent listés).\n\
Dans l'application : Ctrl+Espace ou Alt+Maj+X ouvre la palette de commandes, Alt+Maj+H l'aide.");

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
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", i18n::tr(USAGE));
        return Ok(());
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("sidetty-tui {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    util::scrub_environment();
    let dirs: Vec<PathBuf> = args.into_iter().map(PathBuf::from).collect();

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
