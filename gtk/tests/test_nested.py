"""Tests du protocole « sidetty lancé dans sidetty » (sans gi), identique à la version terminal."""

import os
import queue
import socket
import tempfile
import unittest

from sidetty.launch import nested


def _ask(path, dirs, timeout=2):
    """Côté lanceur (version terminal, `tui/src/launch/nested.rs`) : envoie la demande, lit le choix."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.settimeout(timeout)
        try:
            sock.connect(path)
            sock.sendall(nested.encode_request(dirs).encode())
            buf = b""
            while b"\n" not in buf:
                chunk = sock.recv(512)
                if not chunk:
                    break
                buf += chunk
        except OSError:
            return None
    return nested.decode_reply(buf.decode())


class ProtocolTest(unittest.TestCase):
    def test_round_trip(self):
        line = nested.encode_request(["/tmp/acme-api", "/tmp/billing worker"])
        self.assertTrue(line.endswith("\n"))
        self.assertEqual(nested.decode_request(line), ["/tmp/acme-api", "/tmp/billing worker"])
        for choice in nested.CHOICES:
            self.assertEqual(nested.decode_reply(nested.encode_reply(choice)), choice)
        self.assertIsNone(nested.decode_reply('{"choice":"later"}'))
        self.assertIsNone(nested.decode_request('{"v":1,"dirs":[]}'))
        self.assertIsNone(nested.decode_request("pas du json"))
        # Champs absents ou inconnus tolérés, et format identique à celui de la version terminal.
        self.assertEqual(nested.decode_request('{"dirs":["/a"]}'), ["/a"])
        self.assertEqual(nested.decode_request('{"v":1,"dirs":["/a"],"window":true}\n'), ["/a"])
        self.assertEqual(nested.decode_reply('{"choice":"here"}\n'), "here")

    def test_remembered(self):
        self.assertIsNone(nested.remembered("ask"))
        self.assertEqual(nested.remembered("here"), "here")
        self.assertEqual(nested.remembered("window"), "window")


class SocketTest(unittest.TestCase):
    def test_server_replies_to_the_launcher(self):
        with tempfile.TemporaryDirectory() as tmp:
            requests = queue.Queue()

            def dispatch(dirs, conn):
                requests.put(dirs)
                nested.reply(conn, "here" if dirs == ["/tmp/acme-api"] else "window")

            server = nested.Server(dispatch, directory=os.path.join(tmp, "sock"))
            self.assertIsNotNone(server.path)
            self.assertEqual(os.stat(os.path.dirname(server.path)).st_mode & 0o777, 0o700)
            try:
                self.assertEqual(_ask(server.path, ["/tmp/acme-api"]), "here")
                self.assertEqual(requests.get(timeout=1), ["/tmp/acme-api"])
                self.assertEqual(_ask(server.path, ["/tmp/a"]), "window")
            finally:
                server.close()
            self.assertFalse(os.path.exists(server.path))
            # Plus d'hôte : le lanceur continue normalement.
            self.assertIsNone(_ask(server.path, ["/tmp/a"]))

    def test_host_closing_without_reply(self):
        with tempfile.TemporaryDirectory() as tmp:
            server = nested.Server(lambda _d, conn: conn.close(), directory=tmp)
            try:
                self.assertIsNone(_ask(server.path, ["/tmp/a"]))
            finally:
                server.close()

    def test_stale_sockets_are_removed(self):
        with tempfile.TemporaryDirectory() as tmp:
            stale = os.path.join(tmp, "ipc-999999999.sock")
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sock.bind(stale)
            sock.close()
            server = nested.Server(lambda *_a: None, directory=tmp)
            try:
                self.assertFalse(os.path.exists(stale))
                self.assertTrue(os.path.exists(server.path))
            finally:
                server.close()


if __name__ == "__main__":
    unittest.main()
