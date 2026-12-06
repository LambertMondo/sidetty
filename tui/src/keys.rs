//! Traduction des touches (lues par crossterm) en octets pour le programme du terminal.

use alacritty_terminal::term::TermMode;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn modifier_param(mods: KeyModifiers) -> u8 {
    1 + mods.contains(KeyModifiers::SHIFT) as u8
        + 2 * mods.contains(KeyModifiers::ALT) as u8
        + 4 * mods.contains(KeyModifiers::CONTROL) as u8
}

fn csi_key(final_byte: char, mods: KeyModifiers, app_cursor: bool) -> Vec<u8> {
    let m = modifier_param(mods);
    if m > 1 {
        format!("\x1b[1;{m}{final_byte}").into_bytes()
    } else if app_cursor {
        format!("\x1bO{final_byte}").into_bytes()
    } else {
        format!("\x1b[{final_byte}").into_bytes()
    }
}

fn tilde_key(code: u8, mods: KeyModifiers) -> Vec<u8> {
    let m = modifier_param(mods);
    if m > 1 { format!("\x1b[{code};{m}~").into_bytes() } else { format!("\x1b[{code}~").into_bytes() }
}

fn ctrl_char(c: char) -> Option<u8> {
    let c = c.to_ascii_lowercase();
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        '@' | ' ' | '2' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// Séquence envoyée par Maj+Entrée : Échap+Entrée quand un programme tourne
/// au premier plan (saut de ligne dans Claude Code…), Entrée simple au prompt du shell.
pub fn shift_enter_bytes(foreground: bool) -> &'static [u8] {
    if foreground { b"\x1b\r" } else { b"\r" }
}

fn kitty_u(codepoint: u32, mods: KeyModifiers) -> Vec<u8> {
    let m = modifier_param(mods);
    if m > 1 { format!("\x1b[{codepoint};{m}u").into_bytes() } else { format!("\x1b[{codepoint}u").into_bytes() }
}

/// Octets envoyés au programme du terminal pour `key`. `outer_enhanced` : le terminal qui
/// affiche sidetty-tui rapporte les touches avec le protocole kitty (sinon crossterm lit les
/// octets 0x1c à 0x1f, envoyés par Ctrl+\, Ctrl+], Ctrl+^ et Ctrl+_ ou Ctrl+/, comme Ctrl+4 à 7).
pub fn encode(key: KeyEvent, mode: TermMode, outer_enhanced: bool) -> Option<Vec<u8>> {
    let mods = key.modifiers;
    let alt = mods.contains(KeyModifiers::ALT);
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let kitty = mode.contains(TermMode::DISAMBIGUATE_ESC_CODES);
    // Ctrl+4 à 7 lus ainsi viennent de l'octet de contrôle d'une autre touche, qu'on ne sait pas
    // nommer à coup sûr (Ctrl+/ et Ctrl+_ donnent le même) : on renvoie cet octet tel quel, comme
    // le programme le recevrait directement du terminal, plutôt que Ctrl+4 à 7 en CSI u.
    let legacy_c0 = |c: char| ctrl && !outer_enhanced && matches!(c, '4'..='7');
    let with_alt = |mut bytes: Vec<u8>| {
        if alt {
            bytes.insert(0, 0x1b);
        }
        bytes
    };
    let bytes = match key.code {
        KeyCode::Char(c) => {
            if kitty && (ctrl || alt) && !legacy_c0(c) {
                let base = if mods.contains(KeyModifiers::SHIFT) && c.is_ascii_uppercase() {
                    c.to_ascii_lowercase()
                } else {
                    c
                };
                kitty_u(base as u32, mods)
            } else if ctrl {
                with_alt(vec![ctrl_char(c)?])
            } else {
                // En protocole clavier kitty, crossterm peut rapporter une lettre minuscule + SHIFT (ex. Alt+Maj+m).
                let c = if mods.contains(KeyModifiers::SHIFT) && c.is_ascii_lowercase() {
                    c.to_ascii_uppercase()
                } else {
                    c
                };
                let mut b = [0u8; 4];
                with_alt(c.encode_utf8(&mut b).as_bytes().to_vec())
            }
        }
        KeyCode::Enter => {
            if kitty && modifier_param(mods) > 1 {
                kitty_u(13, mods)
            } else {
                with_alt(vec![b'\r'])
            }
        }
        KeyCode::Tab => {
            if kitty && modifier_param(mods) > 1 {
                kitty_u(9, mods)
            } else {
                with_alt(vec![b'\t'])
            }
        }
        KeyCode::BackTab => {
            if kitty {
                kitty_u(9, mods | KeyModifiers::SHIFT)
            } else {
                b"\x1b[Z".to_vec()
            }
        }
        KeyCode::Backspace => {
            if kitty && modifier_param(mods) > 1 {
                kitty_u(127, mods)
            } else if ctrl {
                with_alt(vec![0x08])
            } else {
                with_alt(vec![0x7f])
            }
        }
        KeyCode::Esc => {
            if kitty {
                kitty_u(27, mods)
            } else {
                vec![0x1b]
            }
        }
        KeyCode::Up => csi_key('A', mods, app_cursor),
        KeyCode::Down => csi_key('B', mods, app_cursor),
        KeyCode::Right => csi_key('C', mods, app_cursor),
        KeyCode::Left => csi_key('D', mods, app_cursor),
        KeyCode::Home => csi_key('H', mods, app_cursor),
        KeyCode::End => csi_key('F', mods, app_cursor),
        KeyCode::Insert => tilde_key(2, mods),
        KeyCode::Delete => tilde_key(3, mods),
        KeyCode::PageUp => tilde_key(5, mods),
        KeyCode::PageDown => tilde_key(6, mods),
        KeyCode::F(n) => match n {
            1..=4 => {
                let c = (b'P' + n - 1) as char;
                let m = modifier_param(mods);
                if m > 1 { format!("\x1b[1;{m}{c}").into_bytes() } else { format!("\x1bO{c}").into_bytes() }
            }
            5 => tilde_key(15, mods),
            6 => tilde_key(17, mods),
            7 => tilde_key(18, mods),
            8 => tilde_key(19, mods),
            9 => tilde_key(20, mods),
            10 => tilde_key(21, mods),
            11 => tilde_key(23, mods),
            12 => tilde_key(24, mods),
            _ => return None,
        },
        _ => return None,
    };
    Some(bytes)
}

/// Événement souris pour un programme qui suit la souris (vim, htop, Claude Code…).
/// `button` : 0 gauche, 1 milieu, 2 droit, 3 aucun (déplacement), 64/65 molette.
pub fn mouse_report(button: u8, motion: bool, pressed: bool, col: u16, row: u16, mods: KeyModifiers, sgr: bool) -> Option<Vec<u8>> {
    let mut code = button as u32;
    if motion {
        code += 32;
    }
    if mods.contains(KeyModifiers::SHIFT) {
        code += 4;
    }
    if mods.contains(KeyModifiers::ALT) {
        code += 8;
    }
    if mods.contains(KeyModifiers::CONTROL) {
        code += 16;
    }
    if sgr {
        return Some(format!("\x1b[<{};{};{}{}", code, col + 1, row + 1, if pressed { 'M' } else { 'm' }).into_bytes());
    }
    // Ancien format (X10) : le relâchement s'écrit « bouton 3 », coordonnées limitées à 223.
    if !pressed && button < 64 {
        code = (code & !3) | 3;
    }
    if col > 222 || row > 222 {
        return None;
    }
    Some(vec![0x1b, b'[', b'M', (32 + code) as u8, (33 + col) as u8, (33 + row) as u8])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    /// `super::encode` avec un terminal extérieur qui rapporte les touches en protocole kitty.
    fn encode(key: KeyEvent, mode: TermMode) -> Option<Vec<u8>> {
        super::encode(key, mode, true)
    }

    #[test]
    fn kitty_pane_keeps_legacy_c0_from_non_kitty_outer_terminal() {
        let kitty = TermMode::DISAMBIGUATE_ESC_CODES;
        let ctrl = KeyModifiers::CONTROL;
        // Terminal extérieur sans protocole kitty : 0x1c à 0x1f lus comme Ctrl+4 à 7.
        for (c, byte) in [('4', 0x1c), ('5', 0x1d), ('6', 0x1e), ('7', 0x1f)] {
            assert_eq!(super::encode(key(KeyCode::Char(c), ctrl), kitty, false), Some(vec![byte]));
            assert_eq!(super::encode(key(KeyCode::Char(c), ctrl | KeyModifiers::ALT), kitty, false), Some(vec![0x1b, byte]));
        }
        assert_eq!(super::encode(key(KeyCode::Char('c'), ctrl), kitty, false), Some(b"\x1b[99;5u".to_vec()));
        // Terminal extérieur en protocole kitty : Ctrl+4 est bien Ctrl+4.
        assert_eq!(super::encode(key(KeyCode::Char('4'), ctrl), kitty, true), Some(b"\x1b[52;5u".to_vec()));
    }

    #[test]
    fn encode_basic_ctrl_alt_and_arrows() {
        let normal = TermMode::empty();
        let app = TermMode::APP_CURSOR;

        assert_eq!(encode(key(KeyCode::Enter, KeyModifiers::NONE), normal), Some(vec![b'\r']));
        assert_eq!(encode(key(KeyCode::Char('c'), KeyModifiers::CONTROL), normal), Some(vec![0x03]));
        assert_eq!(encode(key(KeyCode::Char(' '), KeyModifiers::CONTROL), normal), Some(vec![0x00]));
        assert_eq!(encode(key(KeyCode::Char('x'), KeyModifiers::ALT), normal), Some(vec![0x1b, b'x']));
        assert_eq!(encode(key(KeyCode::Char('é'), KeyModifiers::NONE), normal), Some("é".as_bytes().to_vec()));
        assert_eq!(encode(key(KeyCode::Backspace, KeyModifiers::NONE), normal), Some(vec![0x7f]));
        assert_eq!(encode(key(KeyCode::Backspace, KeyModifiers::CONTROL), normal), Some(vec![0x08]));

        assert_eq!(encode(key(KeyCode::Up, KeyModifiers::NONE), normal), Some(b"\x1b[A".to_vec()));
        assert_eq!(encode(key(KeyCode::Up, KeyModifiers::NONE), app), Some(b"\x1bOA".to_vec()));
        assert_eq!(encode(key(KeyCode::Down, KeyModifiers::CONTROL), app), Some(b"\x1b[1;5B".to_vec()));
        assert_eq!(encode(key(KeyCode::F(1), KeyModifiers::NONE), normal), Some(b"\x1bOP".to_vec()));
        assert_eq!(encode(key(KeyCode::Delete, KeyModifiers::NONE), normal), Some(b"\x1b[3~".to_vec()));
    }

    #[test]
    fn shift_enter_depends_on_foreground_process() {
        assert_eq!(shift_enter_bytes(true), b"\x1b\r");
        assert_eq!(shift_enter_bytes(false), b"\r");
    }

    #[test]
    fn encode_kitty_disambiguated_forms() {
        use ratatui::crossterm::event::{KeyEventKind, KeyEventState};

        let normal = TermMode::empty();
        // Échap, Tab / Maj+Tab, Retour arrière, Alt+Entrée, Entrée du pavé numérique.
        assert_eq!(encode(key(KeyCode::Esc, KeyModifiers::NONE), normal), Some(vec![0x1b]));
        assert_eq!(encode(key(KeyCode::Tab, KeyModifiers::NONE), normal), Some(vec![b'\t']));
        assert_eq!(encode(key(KeyCode::BackTab, KeyModifiers::SHIFT), normal), Some(b"\x1b[Z".to_vec()));
        assert_eq!(encode(key(KeyCode::Backspace, KeyModifiers::ALT), normal), Some(vec![0x1b, 0x7f]));
        assert_eq!(encode(key(KeyCode::Enter, KeyModifiers::ALT), normal), Some(b"\x1b\r".to_vec()));
        let kp_enter = KeyEvent::new_with_kind_and_state(
            KeyCode::Enter,
            KeyModifiers::NONE,
            KeyEventKind::Press,
            KeyEventState::KEYPAD,
        );
        assert_eq!(encode(kp_enter, normal), Some(vec![b'\r']));
        // Alt+Maj+lettre : CSI u envoie la minuscule + ALT|SHIFT.
        assert_eq!(
            encode(key(KeyCode::Char('m'), KeyModifiers::ALT | KeyModifiers::SHIFT), normal),
            Some(vec![0x1b, b'M'])
        );
        assert_eq!(
            encode(key(KeyCode::Char('M'), KeyModifiers::ALT | KeyModifiers::SHIFT), normal),
            Some(vec![0x1b, b'M'])
        );
        // Ctrl+Maj+lettre et Ctrl+Espace.
        assert_eq!(
            encode(key(KeyCode::Char('c'), KeyModifiers::CONTROL | KeyModifiers::SHIFT), normal),
            Some(vec![0x03])
        );
        assert_eq!(encode(key(KeyCode::Char(' '), KeyModifiers::CONTROL), normal), Some(vec![0x00]));

        // Quand le programme dans le PTY active le protocole clavier kitty (ex. Helix : CSI > 5 u),
        // Échap et les touches avec modificateurs sont encodés en CSI u sans ambiguïté.
        let kitty = TermMode::DISAMBIGUATE_ESC_CODES;
        assert_eq!(encode(key(KeyCode::Esc, KeyModifiers::NONE), kitty), Some(b"\x1b[27u".to_vec()));
        assert_eq!(encode(key(KeyCode::Enter, KeyModifiers::NONE), kitty), Some(vec![b'\r']));
        assert_eq!(encode(key(KeyCode::Enter, KeyModifiers::SHIFT), kitty), Some(b"\x1b[13;2u".to_vec()));
        assert_eq!(encode(key(KeyCode::Tab, KeyModifiers::NONE), kitty), Some(vec![b'\t']));
        assert_eq!(encode(key(KeyCode::BackTab, KeyModifiers::SHIFT), kitty), Some(b"\x1b[9;2u".to_vec()));
        assert_eq!(encode(key(KeyCode::Backspace, KeyModifiers::NONE), kitty), Some(vec![0x7f]));
        assert_eq!(encode(key(KeyCode::Backspace, KeyModifiers::CONTROL), kitty), Some(b"\x1b[127;5u".to_vec()));
        assert_eq!(encode(key(KeyCode::Char('c'), KeyModifiers::CONTROL), kitty), Some(b"\x1b[99;5u".to_vec()));
        assert_eq!(encode(key(KeyCode::Char('C'), KeyModifiers::ALT | KeyModifiers::SHIFT), kitty), Some(b"\x1b[99;4u".to_vec()));
        assert_eq!(encode(key(KeyCode::Char('a'), KeyModifiers::NONE), kitty), Some(b"a".to_vec()));
        assert_eq!(encode(key(KeyCode::Char('A'), KeyModifiers::SHIFT), kitty), Some(b"A".to_vec()));
        assert_eq!(encode(key(KeyCode::Char('é'), KeyModifiers::NONE), kitty), Some("é".as_bytes().to_vec()));
    }
}
