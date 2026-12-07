#!/usr/bin/env python3
"""Inspect logical controls in a live Strata shell or a saved gallery snapshot."""
import argparse
import base64
import json
import os
from pathlib import Path
import socket
import struct
import time
from xml.etree import ElementTree as ET


def read_socket(path):
    for delay in (0, .025, .05, .1, .2):
        if delay:
            time.sleep(delay)
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
            client.settimeout(4)
            client.connect(str(path))
            with client.makefile("rb") as reply:
                tree = json.load(reply)
        if tree.get("error") != "busy":
            return tree
    raise RuntimeError("inspector is busy serving other readers")


def walk(nodes, parent=""):
    for node in nodes:
        path = f"{parent}/{node['id']}"
        yield path, node
        yield from walk(node.get("children", ()), path)


def at_point(nodes, point):
    px, py = point
    for node in reversed(nodes):
        x, y, w, h = node["bounds"]
        if x <= px < x + w and y <= py < y + h:
            return [node, *at_point(node.get("children", ()), point)]
    return []


def overlay(output, png):
    data = png.read_bytes()
    if data[:16] != b'\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR':
        raise ValueError("the background must be a PNG screenshot")
    width, height = struct.unpack(">II", data[16:24])
    w, h = output["size"]
    # Fractional clients round the two axes independently.
    if abs(width * h - height * w) > max(w, h):
        raise ValueError("screenshot aspect ratio differs from the selected output")
    root = ET.Element("svg", xmlns="http://www.w3.org/2000/svg", width=str(width),
                      height=str(height), viewBox=f"0 0 {w} {h}")
    ET.SubElement(root, "image", width=str(w), height=str(h), preserveAspectRatio="none",
                  href="data:image/png;base64," + base64.b64encode(data).decode())
    for path, node in walk(output["surfaces"]):
        x, y, w, h = node["bounds"]
        focused = node["focused"]
        rect = ET.SubElement(root, "rect", x=str(x), y=str(y), width=str(w), height=str(h),
                             stroke="#ffd166" if focused else "#56d6ff",
                             fill="#ffd166" if focused else "transparent",
                             attrib={"fill-opacity": ".24" if focused else "0",
                                     "stroke-width": "2" if focused else "1"})
        ET.SubElement(rect, "title").text = f"{path} · {node['role']} · {node['name']}"
    return ET.tostring(root, encoding="unicode")


def describe(path, node):
    flags = [name for name in ("focused", "checked", "selected", "expanded") if node.get(name)]
    if not node["enabled"]:
        flags.append("disabled")
    if "value" in node:
        flags.append("{current}/{maximum}".format(**node["value"]))
    if "text" in node:
        text = node["text"]
        flags.extend([f"text={json.dumps(text['content'], ensure_ascii=False)}", f"caret={text['caret']}"])
        if "selection" in text:
            start, end = text["selection"]
            flags.append(f"selection={start}..{end}")
    description = node.get("description")
    label = f"{node['name']} ({description})" if description and description != node["name"] else node["name"]
    return f"{path}  {node['role']}  {label}  {tuple(node['bounds'])}  {' '.join(flags)}".rstrip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--socket", type=Path, help="socket printed by strata-shell --inspect")
    source.add_argument("--file", type=Path, help="saved JSON snapshot")
    parser.add_argument("--output", help="output name for tree, bounds, focus or overlay queries")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--at", type=int, nargs=2, metavar=("X", "Y"), help="inspect an output-local logical point")
    mode.add_argument("--focused", action="store_true", help="show focused controls")
    mode.add_argument("--json", action="store_true", help="write the complete snapshot")
    mode.add_argument("--overlay", type=Path, metavar="PNG", help="write a standalone SVG overlay for a capture")
    args = parser.parse_args()
    try:
        if args.file:
            tree = json.loads(args.file.read_text())
        else:
            path = args.socket
            if path is None:
                if not os.environ.get("WAYLAND_DISPLAY") or not os.environ.get("XDG_RUNTIME_DIR"):
                    parser.error("specify --socket or run inside the inspected session")
                path = Path(os.environ["XDG_RUNTIME_DIR"]) / (os.environ["WAYLAND_DISPLAY"] + "-inspect")
            tree = read_socket(path)
        if tree["version"] != 1:
            parser.error("unsupported snapshot version")
        if args.json:
            if args.output:
                parser.error("--json includes all outputs")
            print(json.dumps(tree, ensure_ascii=False, indent=2))
            return
        outputs = [o for o in tree["outputs"] if not args.output or o["name"] == args.output]
        if not outputs:
            parser.error("no matching output")
        if args.overlay:
            if len(outputs) != 1:
                parser.error("select a single output with --output")
            print(overlay(outputs[0], args.overlay))
            return
        for output in outputs:
            print(f"{output['name']}  {tuple(output['size'])} logical  {output['scale']:g}×")
            nodes = output["surfaces"]
            if args.at:
                path = ""
                for node in at_point(nodes, args.at):
                    path += "/" + node["id"]
                    print(describe(path, node))
            else:
                for path, node in walk(nodes):
                    if not args.focused or node["focused"]:
                        print(describe(path, node))
    except (OSError, RuntimeError, ValueError, KeyError, struct.error) as error:
        parser.exit(1, f"Could not inspect Strata: {error}\n")


if __name__ == "__main__":
    main()
