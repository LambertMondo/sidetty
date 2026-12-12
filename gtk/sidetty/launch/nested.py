"""sidetty-tui lancé depuis un terminal de sidetty : au lieu d'ouvrir sa propre fenêtre sans
prévenir, le lanceur demande à l'instance hôte s'il doit plutôt tourner dans ce terminal.

L'hôte écoute sur un socket Unix privé (dossier en 0700) et donne son chemin à ses terminaux
dans `SIDETTY_IPC`. Le lanceur (`tui/src/launch/nested.rs`, la version terminal : l'application de
bureau, elle, ne peut s'ouvrir que dans une fenêtre) s'y connecte, envoie une ligne JSON
`{"v":1,"dirs":["/chemin"]}` (les dossiers, montrés dans la question) et attend la réponse, une
ligne `{"choice":"here"}` (dans ce terminal), `{"choice":"window"}` ou `{"choice":"cancel"}`.
Sans réponse lisible (hôte fermé, ancienne version), le lanceur continue comme d'habitude.
Ce module n'importe pas GTK.
"""

import json
import os
import socket
import stat
import threading

ENV_VAR = "SIDETTY_IPC"
PROTOCOL = 1
MAX_REQUEST = 64 * 1024
CHOICES = ("here", "window", "cancel")
# Réglage `nested_launch` : "ask" (demander), "here" ou "window" (choix mémorisé).
POLICIES = ("ask", "here", "window")
# Socket de cette instance une fois l'écoute lancée (donné aux terminaux dans `SIDETTY_IPC`).
HOST_SOCKET = None


def encode_request(dirs):
    return json.dumps({"v": PROTOCOL, "dirs": [str(d) for d in dirs]}) + "\n"


def decode_request(line):
    """Renvoie la liste des dossiers, ou None si la ligne est illisible ou sans dossier."""
    try:
        data = json.loads(line)
    except (ValueError, TypeError):
        return None
    if not isinstance(data, dict):
        return None
    dirs = data.get("dirs")
    if not isinstance(dirs, list) or not dirs or not all(isinstance(d, str) for d in dirs):
        return None
    return dirs


def encode_reply(choice):
    return json.dumps({"choice": choice}) + "\n"


def decode_reply(line):
    try:
        data = json.loads(line)
    except (ValueError, TypeError):
        return None
    choice = data.get("choice") if isinstance(data, dict) else None
    return choice if choice in CHOICES else None


def remembered(policy):
    """Choix mémorisé (`here`, `window`) ou None pour demander."""
    return policy if policy in ("here", "window") else None


# -- côté hôte ------------------------------------------------------------- #


def socket_dirs():
    """Dossiers possibles du socket : celui de la session, sinon (absent, ou chemin trop long
    pour un socket Unix) un dossier privé dans `/tmp`."""
    dirs = []
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if runtime:
        dirs.append(os.path.join(runtime, "sidetty"))
    dirs.append(os.path.join("/tmp", f"sidetty-{os.getuid()}"))
    return dirs


def _remove_stale_sockets(directory):
    try:
        names = os.listdir(directory)
    except OSError:
        return
    for name in names:
        if not (name.startswith("ipc-") and name.endswith(".sock")):
            continue
        pid = name[4:-5]
        if pid.isdigit() and not os.path.exists(f"/proc/{pid}"):
            try:
                os.unlink(os.path.join(directory, name))
            except OSError:
                pass


def _read_request(conn):
    conn.settimeout(2)
    buf = b""
    while b"\n" not in buf:
        chunk = conn.recv(4096)
        if not chunk:
            break
        buf += chunk
        if len(buf) > MAX_REQUEST:
            return None
    conn.settimeout(None)
    return decode_request(buf.decode("utf-8", "replace"))


class Server:
    """Écoute (un fil, aucune activité sans connexion). Chaque demande lisible est passée à
    `dispatch(dirs, conn)`, appelée depuis un fil : l'hôte la renvoie dans sa boucle
    (GLib.idle_add) et répond avec `reply(conn, choice)`."""

    def __init__(self, dispatch, directory=None):
        self.dispatch = dispatch
        self.path = None
        self._sock = None
        for candidate in [directory] if directory else socket_dirs():
            bound = self._bind_in(candidate)
            if bound is not None:
                self.path, self._sock = bound
                threading.Thread(target=self._serve, daemon=True).start()
                return

    @staticmethod
    def _bind_in(directory):
        sock = None
        try:
            os.makedirs(directory, mode=0o700, exist_ok=True)
            st = os.lstat(directory)
            if not stat.S_ISDIR(st.st_mode) or st.st_uid != os.getuid():
                return None
            if st.st_mode & 0o077:
                os.chmod(directory, 0o700)
            _remove_stale_sockets(directory)
            path = os.path.join(directory, f"ipc-{os.getpid()}.sock")
            try:
                os.unlink(path)
            except FileNotFoundError:
                pass
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sock.bind(path)
            sock.listen(8)
        except OSError:
            if sock is not None:
                sock.close()
            return None
        return path, sock

    def _serve(self):
        while True:
            try:
                conn, _ = self._sock.accept()
            except OSError:
                return
            threading.Thread(target=self._handle, args=(conn,), daemon=True).start()

    def _handle(self, conn):
        try:
            req = _read_request(conn)
        except OSError:
            req = None
        if req is None:
            conn.close()
            return
        self.dispatch(req, conn)

    def close(self):
        if self._sock is not None:
            try:
                self._sock.close()
            except OSError:
                pass
            self._sock = None
        if self.path:
            try:
                os.unlink(self.path)
            except OSError:
                pass


def reply(conn, choice):
    """Répond au lanceur (sans effet s'il s'est déjà arrêté), puis ferme le flux."""
    if conn is None:
        return
    try:
        conn.settimeout(1)
        conn.sendall(encode_reply(choice).encode())
    except OSError:
        pass
    finally:
        try:
            conn.close()
        except OSError:
            pass
