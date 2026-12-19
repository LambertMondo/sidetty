//! Icône de la fenêtre de sidetty-tui dans la barre des tâches et le sélecteur de fenêtres.
//!
//! Sous Wayland, le bureau ne lit pas d'icône dans la fenêtre : il cherche le fichier `.desktop`
//! dont le nom (ou `StartupWMClass`) correspond à l'app_id. On installe donc, au lancement en
//! fenêtre, une entrée cachée (`NoDisplay=true`, absente du lanceur d'applications) et l'icône
//! de sidetty dans `~/.local/share`. Sous X11, la fenêtre porte en plus l'icône elle-même
//! (`_NET_WM_ICON`), pour les bureaux qui ne passent pas par le `.desktop`.

use std::path::{Path, PathBuf};

#[cfg(feature = "window")]
use winit::window::Icon;

use crate::util;

/// app_id Wayland et classe `WM_CLASS` X11 de la fenêtre : nom du fichier `.desktop` installé.
/// Distinct de celui de l'application de bureau, qui a sa propre entrée.
pub const APP_ID: &str = "io.github.LambertMondo.SidettyTui";

/// L'icône de l'application de bureau (lien vers `gtk/sidetty/data/icons/…`).
const ICON_SVG: &str = include_str!("../../assets/icon.svg");

/// La même icône en RGBA 64×64, pour X11. Régénérer après un changement du SVG :
/// `python3 -c 'import gi; gi.require_version("GdkPixbuf", "2.0"); from gi.repository import GdkPixbuf;
/// p = GdkPixbuf.Pixbuf.new_from_file_at_size("tui/assets/icon.svg", 64, 64); s = p.get_rowstride();
/// d = p.get_pixels(); open("tui/assets/icon-64.rgba", "wb").write(b"".join(d[y*s:y*s+256] for y in range(64)))'`
#[cfg(feature = "window")]
const ICON_RGBA: &[u8] = include_bytes!("../../assets/icon-64.rgba");
#[cfg(feature = "window")]
const ICON_SIZE: u32 = 64;

#[cfg(feature = "window")]
pub fn window_icon() -> Option<Icon> {
    Icon::from_rgba(ICON_RGBA.to_vec(), ICON_SIZE, ICON_SIZE).ok()
}

/// Installe (ou met à jour) l'entrée `.desktop` et l'icône. Ne réécrit rien si elles sont déjà
/// à jour ; en cas d'erreur, la fenêtre n'a simplement pas d'icône.
#[cfg(feature = "window")]
pub fn install() {
    let Some(exe) = std::env::current_exe().ok().and_then(|p| p.to_str().map(str::to_owned)) else {
        return;
    };
    let entry = data_home().join("applications").join(format!("{APP_ID}.desktop"));
    if let Some(icon) = install_icon() {
        if let Some(icon_path) = icon.to_str() {
            let _ = write_if_changed(&entry, &desktop_entry(&exe, icon_path));
        }
    }
}

/// Également utilisée par notify-send en mode terminal, sans entrée de lanceur.
pub fn install_icon() -> Option<PathBuf> {
    let icon = data_home().join("icons/hicolor/scalable/apps").join(format!("{APP_ID}.svg"));
    write_if_changed(&icon, ICON_SVG).ok()?;
    Some(icon)
}

fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| util::home_dir().join(".local/share"))
}

/// Contenu de l'entrée `.desktop`. L'icône est donnée par son chemin : pas de cache de thème
/// d'icônes à mettre à jour.
#[cfg(feature = "window")]
fn desktop_entry(exe: &str, icon: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Sidetty TUI\n\
         Comment=sidetty-tui in its own window\n\
         Comment[fr]=sidetty-tui dans sa propre fenêtre\n\
         Exec={} --window %F\n\
         Icon={}\n\
         Terminal=false\n\
         NoDisplay=true\n\
         StartupNotify=false\n\
         StartupWMClass={APP_ID}\n",
        exec_arg(exe),
        icon.replace('\\', "\\\\"),
    )
}

/// Chemin de l'exécutable dans `Exec=` : entre guillemets s'il contient un caractère réservé
/// (spécification Desktop Entry), `%` doublé, puis échappement de chaîne du fichier (`\` → `\\`).
#[cfg(feature = "window")]
fn exec_arg(path: &str) -> String {
    let path = path.replace('%', "%%");
    let arg = if path.chars().any(|c| " \t\n\"'\\><~|&;$*?#()`".contains(c)) {
        let mut quoted = String::from("\"");
        for c in path.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                quoted.push('\\');
            }
            quoted.push(c);
        }
        quoted.push('"');
        quoted
    } else {
        path
    };
    arg.replace('\\', "\\\\")
}

fn write_if_changed(path: &Path, content: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == content) {
        return Ok(());
    }
    let dir = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?.to_string_lossy();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    use std::io::Write;
    let mut file = std::fs::File::create_new(&tmp)?;
    if let Err(err) = file.write_all(content.as_bytes()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(feature = "window")]
    fn desktop_entry_matches_the_window_and_quotes_the_command() {
        let entry = desktop_entry("/home/me/.local/bin/sidetty-tui", "/home/me/.local/share/icons/x.svg");
        assert!(entry.contains("\nExec=/home/me/.local/bin/sidetty-tui --window %F\n"));
        assert!(entry.contains("\nIcon=/home/me/.local/share/icons/x.svg\n"));
        assert!(entry.contains("\nNoDisplay=true\n"));
        assert!(entry.contains(&format!("\nStartupWMClass={APP_ID}\n")));

        assert_eq!(exec_arg("/opt/my apps/sidetty-tui"), "\"/opt/my apps/sidetty-tui\"");
        assert_eq!(exec_arg("/opt/100%/sidetty-tui"), "/opt/100%%/sidetty-tui");
        assert_eq!(exec_arg("/opt/a$b/x"), "\"/opt/a\\\\$b/x\"");
    }

    #[test]
    #[cfg(feature = "window")]
    fn icon_is_the_desktop_app_icon() {
        assert_eq!(ICON_RGBA.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        assert!(ICON_SVG.starts_with("<svg"));
        assert!(window_icon().is_some());
    }

    #[test]
    fn write_if_changed_only_rewrites_new_content() {
        let dir = std::env::temp_dir().join(format!("sidetty-desktop-{}", std::process::id()));
        let path = dir.join("applications").join("x.desktop");
        write_if_changed(&path, "a").unwrap();
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_if_changed(&path, "a").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before);
        write_if_changed(&path, "b").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "b");
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "pas de fichier temporaire restant");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
