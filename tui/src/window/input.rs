//! Traduction des événements `winit` (clavier, souris, IME, bords de fenêtre)
//! en événements `crossterm` consommés par `App`, plus détection des raccourcis hôte
//! (plein écran, zoom police, copier/coller) et des zones de redimensionnement borderless.

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton,
};
use ratatui::layout::Rect;
use winit::event::{ElementState, KeyEvent as WinitKeyEvent, MouseButton as WinitMouseButton};
use winit::keyboard::{Key, KeyCode as PhysicalKeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{CursorIcon, ResizeDirection};

use crate::app::{App, Modal};
use crate::terminal::layout::Dir;

/// Action gérée directement par la fenêtre hôte (comme le ferait un émulateur de terminal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostAction {
    ToggleFullscreen,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Copy,
    Paste,
}

/// Convertit l'état des modificateurs `winit` vers `crossterm::event::KeyModifiers`.
pub fn to_modifiers(mods: ModifiersState) -> KeyModifiers {
    let mut out = KeyModifiers::NONE;
    if mods.shift_key() {
        out |= KeyModifiers::SHIFT;
    }
    if mods.control_key() {
        out |= KeyModifiers::CONTROL;
    }
    if mods.alt_key() {
        out |= KeyModifiers::ALT;
    }
    if mods.super_key() {
        out |= KeyModifiers::SUPER;
    }
    out
}

/// Convertit un bouton souris `winit` vers `crossterm`.
pub fn to_mouse_button(button: WinitMouseButton) -> Option<MouseButton> {
    match button {
        WinitMouseButton::Left => Some(MouseButton::Left),
        WinitMouseButton::Right => Some(MouseButton::Right),
        WinitMouseButton::Middle => Some(MouseButton::Middle),
        _ => None,
    }
}

/// Vérifie si l'événement clavier correspond à un raccourci de la fenêtre hôte.
pub fn host_shortcut(ev: &WinitKeyEvent, mods: ModifiersState) -> Option<HostAction> {
    if ev.state != ElementState::Pressed {
        return None;
    }
    let ctrl = mods.control_key();
    let shift = mods.shift_key();
    let alt = mods.alt_key();
    let super_k = mods.super_key();

    if super_k || alt {
        return None;
    }

    // F11 : plein écran.
    if !ctrl && !shift && matches!(ev.logical_key, Key::Named(NamedKey::F11)) {
        return Some(HostAction::ToggleFullscreen);
    }

    // Maj+Inser : coller (standard Linux/X11/Wayland).
    if !ctrl && shift && matches!(ev.logical_key, Key::Named(NamedKey::Insert)) {
        return Some(HostAction::Paste);
    }

    if !ctrl {
        return None;
    }

    // Ctrl+Maj+C / Ctrl+Maj+V : copier / coller.
    if shift {
        let base = ev.key_without_modifiers();
        if let Key::Character(ref s) = ev.logical_key {
            if s.eq_ignore_ascii_case("c") {
                return Some(HostAction::Copy);
            }
            if s.eq_ignore_ascii_case("v") {
                return Some(HostAction::Paste);
            }
        }
        if let Key::Character(ref s) = base {
            if s.eq_ignore_ascii_case("c") {
                return Some(HostAction::Copy);
            }
            if s.eq_ignore_ascii_case("v") {
                return Some(HostAction::Paste);
            }
        }
    }

    // Zoom : Ctrl++ / Ctrl+= / Ctrl+- / Ctrl+0 (y compris `à` sur AZERTY et pavé numérique).
    if let PhysicalKey::Code(code) = ev.physical_key {
        match code {
            PhysicalKeyCode::NumpadAdd => return Some(HostAction::ZoomIn),
            PhysicalKeyCode::NumpadSubtract => return Some(HostAction::ZoomOut),
            PhysicalKeyCode::Numpad0 => return Some(HostAction::ZoomReset),
            _ => {}
        }
    }
    if let Key::Character(ref s) = ev.logical_key {
        match s.as_str() {
            "+" | "=" => return Some(HostAction::ZoomIn),
            "-" => return Some(HostAction::ZoomOut),
            "0" | "à" | "À" => return Some(HostAction::ZoomReset),
            _ => {}
        }
    }
    if let Key::Character(ref s) = ev.key_without_modifiers() {
        match s.as_str() {
            "+" | "=" => return Some(HostAction::ZoomIn),
            "-" if !shift => return Some(HostAction::ZoomOut),
            "0" | "à" | "À" => return Some(HostAction::ZoomReset),
            _ => {}
        }
    }

    None
}

/// Traduit un événement clavier `winit` en `crossterm::event::Event`.
pub fn translate_key(ev: &WinitKeyEvent, mods: ModifiersState) -> Option<Event> {
    if ev.state != ElementState::Pressed {
        return None;
    }
    let kind = if ev.repeat { KeyEventKind::Repeat } else { KeyEventKind::Press };
    let mut cmods = to_modifiers(mods);

    let code = match &ev.logical_key {
        Key::Named(named) => match named {
            NamedKey::Enter => KeyCode::Enter,
            NamedKey::Tab => {
                if cmods.contains(KeyModifiers::SHIFT) {
                    KeyCode::BackTab
                } else {
                    KeyCode::Tab
                }
            }
            NamedKey::Space => KeyCode::Char(' '),
            NamedKey::Backspace => KeyCode::Backspace,
            NamedKey::Escape => KeyCode::Esc,
            NamedKey::ArrowUp => KeyCode::Up,
            NamedKey::ArrowDown => KeyCode::Down,
            NamedKey::ArrowLeft => KeyCode::Left,
            NamedKey::ArrowRight => KeyCode::Right,
            NamedKey::Home => KeyCode::Home,
            NamedKey::End => KeyCode::End,
            NamedKey::PageUp => KeyCode::PageUp,
            NamedKey::PageDown => KeyCode::PageDown,
            NamedKey::Insert => KeyCode::Insert,
            NamedKey::Delete => KeyCode::Delete,
            NamedKey::F1 => KeyCode::F(1),
            NamedKey::F2 => KeyCode::F(2),
            NamedKey::F3 => KeyCode::F(3),
            NamedKey::F4 => KeyCode::F(4),
            NamedKey::F5 => KeyCode::F(5),
            NamedKey::F6 => KeyCode::F(6),
            NamedKey::F7 => KeyCode::F(7),
            NamedKey::F8 => KeyCode::F(8),
            NamedKey::F9 => KeyCode::F(9),
            NamedKey::F10 => KeyCode::F(10),
            NamedKey::F11 => KeyCode::F(11),
            NamedKey::F12 => KeyCode::F(12),
            // Touches modificatrices seules ou touches sans équivalent terminal : ignorées.
            _ => return None,
        },
        Key::Character(text) => {
            let mut chars = text.chars();
            let first = chars.next()?;
            if chars.next().is_some() {
                // Plusieurs caractères d'un coup (séquence composée / emoji).
                return Some(Event::Paste(text.to_string()));
            }
            // Sous XKB/Wayland, Ctrl+lettre peut parfois produire un octet de contrôle (0x01..0x1f) :
            // on reprend alors le caractère de base sans modificateur pour garder un `KeyCode::Char` propre.
            let ch = if first.is_control() && (mods.control_key() || mods.alt_key()) {
                match ev.key_without_modifiers() {
                    Key::Character(base) => base.chars().next().unwrap_or(first),
                    Key::Named(NamedKey::Space) => ' ',
                    _ => first,
                }
            } else {
                first
            };
            // Sur certains claviers (AZERTY), Maj+touche donne déjà le symbole majuscule ou chiffre ;
            // on ne garde pas un modificateur `SHIFT` superflu si ni Ctrl ni Alt ne sont pressés
            // et que le caractère n'est pas une lettre ASCII, afin que tous les filtres `App` restent propres.
            if !mods.control_key() && !mods.alt_key() && !ch.is_ascii_alphabetic() {
                cmods.remove(KeyModifiers::SHIFT);
            }
            KeyCode::Char(ch)
        }
        Key::Dead(_) | Key::Unidentified(_) => return None,
    };

    Some(Event::Key(KeyEvent {
        code,
        modifiers: cmods,
        kind,
        state: KeyEventState::NONE,
    }))
}

/// Détecte si le pointeur physique `(px, py)` se trouve dans la bordure de redimensionnement
/// de la fenêtre borderless (désactivé en plein écran ou fenêtre maximisée).
pub fn resize_direction_at(
    px: f64,
    py: f64,
    width: f64,
    height: f64,
    scale_factor: f64,
    maximized_or_fullscreen: bool,
) -> Option<ResizeDirection> {
    if maximized_or_fullscreen || width <= 0.0 || height <= 0.0 {
        return None;
    }
    let edge = 6.0 * scale_factor;
    let corner = 14.0 * scale_factor;

    let left = px < edge;
    let right = px >= width - edge;
    let top = py < edge;
    let bottom = py >= height - edge;

    if !left && !right && !top && !bottom {
        return None;
    }
    let near_left = px < corner;
    let near_right = px >= width - corner;
    let near_top = py < corner;
    let near_bottom = py >= height - corner;

    Some(match (near_left, near_right, near_top, near_bottom) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (_, true, true, _) => ResizeDirection::NorthEast,
        (true, _, _, true) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        _ if left => ResizeDirection::West,
        _ if right => ResizeDirection::East,
        _ if top => ResizeDirection::North,
        _ => ResizeDirection::South,
    })
}

pub fn cursor_for_resize(dir: ResizeDirection) -> CursorIcon {
    match dir {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::NsResize,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::EwResize,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::NwseResize,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::NeswResize,
    }
}

/// Choisit une icône de curseur cohérente avec l'élément survolé dans `sidetty-tui`.
pub fn cursor_for_cell(app: &App, col: u16, row: u16, ctrl_held: bool) -> CursorIcon {
    if !matches!(app.modal, Modal::None) {
        return CursorIcon::Default;
    }
    let inside = |r: &Rect| col >= r.x && col < r.x + r.width && row >= r.y && row < r.y + r.height;
    if app.hit.sidebar_border.is_some_and(|r| inside(&r)) || app.hit.viewer_border.is_some_and(|r| inside(&r)) {
        return CursorIcon::ColResize;
    }
    if app.hit.projects_border.is_some_and(|r| inside(&r)) || app.hit.graph_border.is_some_and(|r| inside(&r)) {
        return CursorIcon::RowResize;
    }
    if let Some(sep) = app.hit.seps.iter().find(|s| inside(&s.rect)) {
        return match sep.dir {
            Dir::Horizontal => CursorIcon::ColResize,
            Dir::Vertical => CursorIcon::RowResize,
        };
    }
    if ctrl_held && app.hover_link.is_some() {
        return CursorIcon::Pointer;
    }
    if app.hit.tabs.iter().any(|(_, r)| inside(r))
        || app.hit.tab_close.iter().any(|(_, r)| inside(r))
        || app.hit.new_tab.is_some_and(|r| inside(&r))
        || app.hit.buttons.iter().any(|(_, r)| inside(r))
        || app.hit.collapse_sidebar.is_some_and(|r| inside(&r))
        || app.hit.add_project.is_some_and(|r| inside(&r))
        || app.hit.viewer_close.is_some_and(|r| inside(&r))
    {
        return CursorIcon::Pointer;
    }
    if app.hit.panes.iter().any(|(_, r)| inside(r)) {
        return CursorIcon::Text;
    }
    CursorIcon::Default
}
