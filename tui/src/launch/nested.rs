//! sidetty-tui lancé depuis un terminal de sidetty : au lieu d'ouvrir sa propre fenêtre sans
//! prévenir, le lanceur demande à l'instance hôte s'il doit plutôt tourner dans ce terminal.
//!
//! L'hôte écoute sur un socket Unix privé (dossier en 0700) et donne son chemin à ses terminaux
//! dans `SIDETTY_IPC`. Le lanceur s'y connecte, envoie une ligne JSON
//! `{"v":1,"dirs":["/chemin"]}` (les dossiers, montrés dans la question) et attend la réponse,
//! une ligne `{"choice":"here"}` (dans ce terminal), `{"choice":"window"}` ou
//! `{"choice":"cancel"}`. Sans réponse lisible (hôte fermé, ancienne version), le lanceur
//! continue comme d'habitude.
//! Le même protocole est implémenté côté GTK (`gtk/sidetty/launch/nested.py`).

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::Sender;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Variable d'environnement donnée aux terminaux : chemin du socket de l'instance hôte.
pub const ENV_VAR: &str = "SIDETTY_IPC";
#[cfg_attr(not(feature = "window"), allow(dead_code))] // côté lanceur : seulement avec une fenêtre
const PROTOCOL: u32 = 1;
/// Taille maximale d'une requête (quelques chemins).
const MAX_REQUEST: u64 = 64 * 1024;

static HOST_SOCKET: OnceLock<PathBuf> = OnceLock::new();

/// Ce que l'utilisateur choisit (ou a mémorisé) pour un sidetty lancé dans sidetty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Lancer sidetty-tui dans le terminal d'où il a été appelé.
    Here,
    /// Le laisser ouvrir sa propre fenêtre.
    Window,
    /// Ne rien lancer.
    Cancel,
}

impl Choice {
    pub fn as_str(self) -> &'static str {
        match self {
            Choice::Here => "here",
            Choice::Window => "window",
            Choice::Cancel => "cancel",
        }
    }

    #[cfg_attr(not(feature = "window"), allow(dead_code))]
    pub fn parse(text: &str) -> Option<Choice> {
        match text {
            "here" => Some(Choice::Here),
            "window" => Some(Choice::Window),
            "cancel" => Some(Choice::Cancel),
            _ => None,
        }
    }
}

/// Réglage `nested_launch` : demander à chaque fois, ou appliquer un choix mémorisé.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Policy {
    #[default]
    Ask,
    Here,
    Window,
}

impl Policy {
    pub fn remembered(self) -> Option<Choice> {
        match self {
            Policy::Ask => None,
            Policy::Here => Some(Choice::Here),
            Policy::Window => Some(Choice::Window),
        }
    }

    /// Valeur TOML à écrire dans `config.toml` pour mémoriser `choice`.
    pub fn config_value(choice: Choice) -> Option<&'static str> {
        match choice {
            Choice::Here => Some("\"here\""),
            Choice::Window => Some("\"window\""),
            Choice::Cancel => None,
        }
    }
}

/// Demande envoyée par le lanceur.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub v: u32,
    pub dirs: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    choice: String,
}

#[cfg_attr(not(feature = "window"), allow(dead_code))] // côté lanceur : seulement avec une fenêtre
pub fn encode_request(dirs: &[PathBuf]) -> String {
    let req = Request { v: PROTOCOL, dirs: dirs.to_vec() };
    let mut line = serde_json::to_string(&req).unwrap_or_default();
    line.push('\n');
    line
}

pub fn decode_request(line: &str) -> Option<Request> {
    let req: Request = serde_json::from_str(line.trim()).ok()?;
    (!req.dirs.is_empty()).then_some(req)
}

pub fn encode_reply(choice: Choice) -> String {
    let mut line = serde_json::to_string(&Reply { choice: choice.as_str().into() }).unwrap_or_default();
    line.push('\n');
    line
}

#[cfg_attr(not(feature = "window"), allow(dead_code))] // côté lanceur : seulement avec une fenêtre
pub fn decode_reply(line: &str) -> Option<Choice> {
    let reply: Reply = serde_json::from_str(line.trim()).ok()?;
    Choice::parse(&reply.choice)
}

// ---------------------------------------------------------------------- //
// Côté lanceur
// ---------------------------------------------------------------------- //

/// Dossiers à ouvrir, en chemins absolus : ceux de la ligne de commande, sinon le dossier courant.
#[cfg_attr(not(feature = "window"), allow(dead_code))] // côté lanceur : seulement avec une fenêtre
pub fn requested_dirs(args: &[PathBuf], cwd: &Path) -> Vec<PathBuf> {
    if args.is_empty() {
        return vec![cwd.to_path_buf()];
    }
    args.iter()
        .map(|a| if a.is_absolute() { a.clone() } else { cwd.join(a) })
        .map(|p| p.canonicalize().unwrap_or(p))
        .filter(|p| p.is_dir())
        .collect()
}

/// Demande à l'instance hôte où lancer sidetty-tui pour `dirs`. `None` : pas d'hôte joignable
/// ou réponse illisible, le lanceur continue normalement. Bloque jusqu'au choix de
/// l'utilisateur ; `on_wait` est appelé si la réponse ne vient pas tout de suite (pas de choix
/// mémorisé).
#[cfg_attr(not(feature = "window"), allow(dead_code))] // côté lanceur : seulement avec une fenêtre
pub fn ask(socket: &Path, dirs: &[PathBuf], on_wait: impl FnOnce()) -> Option<Choice> {
    if dirs.is_empty() {
        return None;
    }
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
    stream.write_all(encode_request(dirs).as_bytes()).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(300))).ok()?;
    let mut on_wait = Some(on_wait);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.contains(&b'\n') || buf.len() > 4096 {
                    break;
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                if let Some(f) = on_wait.take() {
                    f();
                }
                stream.set_read_timeout(None).ok()?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    decode_reply(&String::from_utf8_lossy(&buf))
}

// ---------------------------------------------------------------------- //
// Côté hôte
// ---------------------------------------------------------------------- //

/// Socket de cette instance, une fois l'écoute lancée (pour `SIDETTY_IPC` des terminaux).
pub fn host_socket() -> Option<&'static Path> {
    HOST_SOCKET.get().map(PathBuf::as_path)
}

/// Dossiers possibles du socket : celui de la session, sinon (absent, ou chemin trop long pour
/// un socket Unix) un dossier privé dans `/tmp`.
fn socket_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(dir).join("sidetty"));
    }
    dirs.push(PathBuf::from("/tmp").join(format!("sidetty-{}", unsafe { libc::getuid() })));
    dirs
}

/// Retire les sockets laissés par des instances qui ne tournent plus.
fn remove_stale_sockets(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.strip_prefix("ipc-")).and_then(|n| n.strip_suffix(".sock")) else {
            continue;
        };
        let Ok(pid) = pid.parse::<i32>() else { continue };
        if !Path::new(&format!("/proc/{pid}")).exists() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Lance l'écoute (un fil, aucune activité sans connexion). Chaque demande lisible arrive à
/// l'application par `make_event`, avec le flux sur lequel répondre.
pub fn listen<E: Send + 'static>(tx: Sender<E>, make_event: fn(Request, UnixStream) -> E) -> Option<PathBuf> {
    let (path, listener) = socket_dirs().iter().find_map(|dir| bind_in(dir))?;
    let _ = HOST_SOCKET.set(path.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let tx = tx.clone();
            // Un fil par connexion : un client lent ne bloque pas les suivants.
            std::thread::spawn(move || {
                if let Some(req) = read_request(&stream) {
                    let _ = tx.send(make_event(req, stream));
                }
            });
        }
    });
    Some(path)
}

fn bind_in(dir: &Path) -> Option<(PathBuf, UnixListener)> {
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).ok()?;
    // Dossier détourné (lien, autre propriétaire) : pas d'écoute ; droits trop larges : resserrés.
    let meta = std::fs::symlink_metadata(dir).ok()?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } {
        return None;
    }
    if meta.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).ok()?;
    }
    remove_stale_sockets(dir);
    let path = dir.join(format!("ipc-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).ok()?;
    Some((path, listener))
}

fn read_request(stream: &UnixStream) -> Option<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut line = String::new();
    BufReader::new(stream.take(MAX_REQUEST)).read_line(&mut line).ok()?;
    stream.set_read_timeout(None).ok()?;
    decode_request(&line)
}

/// Répond au lanceur (sans effet s'il s'est déjà arrêté).
pub fn reply(stream: Option<UnixStream>, choice: Choice) {
    if let Some(mut stream) = stream {
        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
        let _ = stream.write_all(encode_reply(choice).as_bytes());
    }
}

/// Supprime le socket de cette instance (à la fermeture).
pub fn cleanup() {
    if let Some(path) = HOST_SOCKET.get() {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn request_and_reply_round_trip() {
        let dirs = vec![PathBuf::from("/tmp/acme-api"), PathBuf::from("/tmp/billing worker")];
        let line = encode_request(&dirs);
        assert!(line.ends_with('\n'));
        let req = decode_request(&line).unwrap();
        assert_eq!(req, Request { v: 1, dirs });
        for choice in [Choice::Here, Choice::Window, Choice::Cancel] {
            assert_eq!(decode_reply(&encode_reply(choice)), Some(choice));
        }
        assert_eq!(decode_reply("{\"choice\":\"later\"}"), None);
        assert_eq!(decode_request("{\"v\":1,\"dirs\":[]}"), None);
        assert_eq!(decode_request("pas du json"), None);
        // Champs absents ou inconnus tolérés (versions futures ou plus anciennes).
        assert_eq!(decode_request("{\"dirs\":[\"/a\"],\"window\":true}").unwrap().dirs, vec![PathBuf::from("/a")]);
    }

    #[test]
    fn requested_dirs_defaults_to_cwd_and_resolves_relative_paths() {
        let tmp = std::env::temp_dir().join(format!("sidetty-nested-{}", std::process::id()));
        let sub = tmp.join("acme-api");
        std::fs::create_dir_all(&sub).unwrap();
        let tmp = tmp.canonicalize().unwrap();
        assert_eq!(requested_dirs(&[], &tmp), vec![tmp.clone()]);
        let got = requested_dirs(&[PathBuf::from("acme-api"), PathBuf::from("absent")], &tmp);
        assert_eq!(got, vec![tmp.join("acme-api")]);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ask_gets_the_host_choice_over_a_socket() {
        let dir = std::env::temp_dir().join(format!("sidetty-nested-sock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("host.sock");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let (tx, rx) = mpsc::channel();
        let host = std::thread::spawn(move || {
            for delay in [0, 600] {
                let (stream, _) = listener.accept().unwrap();
                let req = read_request(&stream).unwrap();
                tx.send(req).unwrap();
                std::thread::sleep(Duration::from_millis(delay));
                reply(Some(stream), if delay == 0 { Choice::Here } else { Choice::Window });
            }
        });
        // Réponse immédiate (choix mémorisé) : pas de message d'attente.
        let mut waited = false;
        let choice = ask(&path, &[PathBuf::from("/tmp/acme-api")], || waited = true);
        assert_eq!(choice, Some(Choice::Here));
        assert!(!waited);
        assert_eq!(rx.recv().unwrap().dirs, vec![PathBuf::from("/tmp/acme-api")]);
        // L'utilisateur prend son temps : message d'attente, puis son choix.
        let choice = ask(&path, &[PathBuf::from("/tmp/acme-api")], || waited = true);
        host.join().unwrap();
        assert_eq!(choice, Some(Choice::Window));
        assert!(waited);
        assert_eq!(rx.recv().unwrap().v, 1);

        // Hôte qui ferme sans répondre : le lanceur continue normalement.
        let listener = UnixListener::bind(dir.join("mute.sock")).unwrap();
        let host = std::thread::spawn(move || drop(listener.accept().unwrap()));
        assert_eq!(ask(&dir.join("mute.sock"), &[PathBuf::from("/tmp/a")], || {}), None);
        host.join().unwrap();
        // Pas d'hôte du tout.
        assert_eq!(ask(&dir.join("absent.sock"), &[PathBuf::from("/tmp/a")], || {}), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
