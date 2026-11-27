//! Sidetty dans le terminal : projets, arbre git et terminaux intégrés,
//! sans fenêtre graphique.

mod app;
mod config;
mod git;
mod graph;
mod keys;
mod layout;
mod logo;
mod pane;
mod state;
mod themes;
mod ui;
mod util;

use std::io::stdout;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste, EnableFocusChange,
    EnableMouseCapture,
};
use ratatui::crossterm::execute;

use app::{App, AppEvent};

const FRAME: Duration = Duration::from_millis(16);
const IDLE_TICK: Duration = Duration::from_millis(250);

const USAGE: &str = "sidetty-tui — projets, arbre git et terminaux intégrés, dans le terminal

Usage : sidetty-tui [DOSSIER…]

Sans argument, le dossier courant devient le projet actif (tes autres projets restent listés).
Dans l'application : Ctrl+Espace ouvre la palette de commandes, Alt+Maj+H l'aide.";

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("sidetty-tui {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    util::scrub_environment();
    let dirs: Vec<PathBuf> = args.into_iter().map(PathBuf::from).collect();

    let mut terminal = ratatui::init();
    execute!(stdout(), EnableMouseCapture, EnableBracketedPaste, EnableFocusChange)?;
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(stdout(), DisableMouseCapture, DisableBracketedPaste, DisableFocusChange);
        previous_hook(info);
    }));

    let (tx, rx) = mpsc::channel();
    {
        let tx = tx.clone();
        thread::spawn(move || {
            while let Ok(ev) = event::read() {
                if tx.send(AppEvent::Input(ev)).is_err() {
                    break;
                }
            }
        });
    }

    let mut app = App::new(tx, dirs);
    let mut last_draw = Instant::now() - FRAME;
    let result = loop {
        // Attente : jusqu'à la prochaine image si l'écran doit être redessiné,
        // sinon un « tick » lent (rafraîchissements git, pastilles).
        let timeout = if app.dirty { FRAME.saturating_sub(last_draw.elapsed()) } else { IDLE_TICK };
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
        if app.dirty && last_draw.elapsed() >= FRAME {
            if let Err(e) = terminal.draw(|f| app.render(f)) {
                break Err(e);
            }
            app.dirty = false;
            last_draw = Instant::now();
        }
    };

    app.shutdown();
    let _ = execute!(stdout(), DisableMouseCapture, DisableBracketedPaste, DisableFocusChange);
    ratatui::restore();
    result
}
