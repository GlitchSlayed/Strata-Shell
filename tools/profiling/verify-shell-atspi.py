#!/usr/bin/env python3
"""Check the running shell through libatspi on its application session bus."""
import argparse
import json
import time

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib


def wait_for(read, label):
    deadline = time.monotonic() + 6
    while time.monotonic() < deadline:
        while GLib.MainContext.default().pending():
            GLib.MainContext.default().iteration(False)
        result = read()
        if result is not None:
            return result
        time.sleep(.04)
    raise RuntimeError(f"Timed out waiting for {label}")


def children(node):
    for index in range(node.get_child_count()):
        child = node.get_child_at_index(index)
        if child:
            yield child


def walk(node):
    yield node
    for child in children(node):
        yield from walk(child)


def open_dialog(shell, button_name, dialog_name):
    def find_dialog():
        return next((n for n in walk(shell) if n.get_role() == Atspi.Role.DIALOG
                     and n.get_name() == dialog_name), None)

    if find_dialog() is None:
        button = next((n for n in walk(shell) if n.get_role() == Atspi.Role.PUSH_BUTTON
                       and n.get_name() == button_name), None)
        if button is None or button.get_n_actions() != 1 or not button.do_action(0):
            raise RuntimeError(f"{button_name} is unavailable on this surface")
        wait_for(find_dialog, dialog_name)


def describe(node, geometry, include_text, text_offset):
    record = dict(id=node.get_accessible_id(), name=node.get_name(), role=node.get_role_name(),
                  focused=node.get_state_set().contains(Atspi.StateType.FOCUSED))
    if include_text and node.get_text_iface() is not None:
        selection = None
        if Atspi.Text.get_n_selections(node):
            span = Atspi.Text.get_selection(node, 0)
            selection = [span.start_offset, span.end_offset]
        record["text"] = dict(content=Atspi.Text.get_text(node, 0, -1),
                              caret=Atspi.Text.get_caret_offset(node), selection=selection)
    if text_offset is not None and node.get_text_iface() is not None:
        if not 0 <= text_offset < node.get_character_count():
            raise RuntimeError(f"Offset {text_offset} is outside the text of {record['name']!r}")
        rect = Atspi.Text.get_character_extents(node, text_offset, Atspi.CoordType.SCREEN)
        record["character"] = dict(offset=text_offset, screen_bounds=[rect.x, rect.y, rect.width, rect.height])
    if geometry and node.get_component_iface() is not None:
        rect = node.get_extents(Atspi.CoordType.SCREEN)
        record["screen_bounds"] = [rect.x, rect.y, rect.width, rect.height]
    if node.get_role() == Atspi.Role.SLIDER and node.get_value_iface() is not None:
        record["value"] = dict(current=node.get_current_value(), minimum=node.get_minimum_value(),
                               maximum=node.get_maximum_value(), increment=node.get_minimum_increment(),
                               text=Atspi.Value.get_text(node))
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    panels = parser.add_mutually_exclusive_group()
    panels.add_argument("--open-calendar", action="store_true", help="activate the clock if the calendar is closed")
    panels.add_argument("--open-quick-settings", action="store_true", help="open the Quick Settings dialog")
    parser.add_argument("--geometry", action="store_true", help="include logical screen bounds for visible components")
    parser.add_argument("--focus-id", metavar="ID", help="request keyboard focus on a unique visible component ID")
    parser.add_argument("--text", action="store_true", help="include live entry contents, caret and selection")
    parser.add_argument("--text-offset", type=int, metavar="N", help="include the screen bounds of a Unicode character in each visible entry")
    args = parser.parse_args()
    Atspi.init()
    try:
        desktop = Atspi.get_desktop(0)
        shell = wait_for(lambda: next((a for a in children(desktop) if a.get_name() == "Strata Shell"), None),
                         "Strata Shell in the desktop registry")
        if args.open_calendar:
            open_dialog(shell, "Date and Time", "Calendar")
        elif args.open_quick_settings:
            open_dialog(shell, "Quick Settings", "Quick Settings")
        if args.focus_id is not None:
            matches = [n for n in walk(shell) if n.get_accessible_id() == args.focus_id]
            if len(matches) != 1:
                raise RuntimeError(f"Expected one visible control with ID {args.focus_id!r}, found {len(matches)}")
            target = matches[0]
            if target.get_component_iface() is None or not target.grab_focus():
                raise RuntimeError(f"The shell declined focus for {args.focus_id!r}")
            wait_for(lambda: True if target.get_state_set().contains(Atspi.StateType.FOCUSED) else None,
                     f"keyboard focus on {args.focus_id!r}")
        records = [describe(n, args.geometry, args.text, args.text_offset) for n in walk(shell)]
        print(json.dumps(records, ensure_ascii=False, indent=2))
    finally:
        Atspi.exit()


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, GLib.Error) as error:
        raise SystemExit(str(error))
