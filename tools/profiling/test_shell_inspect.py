import base64
from pathlib import Path
import socket
import threading
from tempfile import TemporaryDirectory
import unittest
from xml.etree import ElementTree as ET

from shell_inspect import at_point, describe, overlay, read_socket, walk


def button(key, rect):
    return dict(id=key, bounds=rect, name="A&B", role="button", focused=True, enabled=True)


class Inspector(unittest.TestCase):
    def test_editable_text_is_quoted_and_keeps_unicode_offsets(self):
        entry = dict(button("command", [0, 0, 45, 20]), text=dict(content='é"🙂', caret=1, selection=[1, 3]))
        line = describe("/run-dialog/command", entry)
        self.assertIn(r'text="é\"🙂"', line)
        self.assertIn("caret=1 selection=1..3", line)

    def test_topmost_visible_path_uses_half_open_edges(self):
        parent = button("popup", [4, 3, 10, 6])
        parent["children"] = [button("first", [4, 3, 5, 6]), button("second", [9, 3, 5, 6])]
        roots = [button("background", [0, 0, 20, 20]), parent]
        self.assertEqual([n["id"] for n in at_point(roots, (9, 5))], ["popup", "second"])
        self.assertEqual([n["id"] for n in at_point(roots, (14, 5))], ["background"])
        self.assertEqual(at_point(roots, (20, 0)), [])
        self.assertEqual([p for p, _ in walk(roots)][-1], "/popup/second")

    def test_reconnects_after_busy_reply(self):
        with TemporaryDirectory() as directory, socket.socket(socket.AF_UNIX) as listener:
            path = str(Path(directory) / "inspector")
            listener.bind(path)
            listener.listen()
            listener.settimeout(3)
            def respond():
                for reply in (b'{"error":"busy"}', b'{"version":1,"outputs":[]}'):
                    stream, _ = listener.accept()
                    with stream:
                        stream.sendall(reply)
            writer = threading.Thread(target=respond)
            writer.start()
            try:
                self.assertEqual(read_socket(path), {"version": 1, "outputs": []})
            finally:
                writer.join()

    def test_overlay_uses_logical_viewport_and_escapes_labels(self):
        png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9WlZqd8AAAAASUVORK5CYII=")
        with TemporaryDirectory() as directory:
            path = Path(directory) / "shot.png"
            path.write_bytes(png)
            out = dict(size=[1, 1], surfaces=[button("button", [0, 0, 1, 1])])
            root = ET.fromstring(overlay(out, path))
            self.assertEqual(root.attrib["viewBox"], "0 0 1 1")
            self.assertIn("A&B", root.find(".//{*}title").text)
            self.assertEqual(root.find("{*}image").attrib["href"].split(",")[1], base64.b64encode(png).decode())
            path.write_bytes(b"partial screenshot")
            with self.assertRaises(ValueError):
                overlay(out, path)
