"""Match only the named Fadogen button on the runner's private display."""

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi


def children(node):
    for index in range(node.get_child_count()):
        child = node.get_child_at_index(index)
        if child:
            yield child


def check():
    Atspi.init()
    apps = [a for a in children(Atspi.get_desktop(0)) if "fadogen" in (a.get_name() or "").lower()]
    if not apps:
        return "no-window"
    seen = set()
    while apps:
        node = apps.pop()
        if node in seen:
            continue
        seen.add(node)
        if node.get_role_name() in ("button", "push button") and node.get_name() == "Manage processes":
            return "focused" if node.get_state_set().contains(Atspi.StateType.FOCUSED) else "found"
        apps.extend(children(node))
    return "no-match"


print(check())
