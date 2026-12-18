"""Only export role counts and whether the known button matched on the disposable desktop."""
from collections import Counter
import gi
import time
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib

def children(node):
    for index in range(node.get_child_count()):
        child = node.get_child_at_index(index)
        if child:
            yield child

def check():
    apps = list(children(Atspi.get_desktop(0)))
    seen = set()
    roles = Counter()
    match = 'no-match'
    while apps and len(seen) < 2000:
        node = apps.pop()
        if node in seen:
            continue
        seen.add(node)
        try:
            role = node.get_role_name()
            roles[role] += 1
            if node.get_name() == 'Manage processes':
                match = 'focused' if node.get_state_set().contains(Atspi.StateType.FOCUSED) else 'found'
                if role not in ('push button','button'):
                    match += '-' + role
            apps.extend(children(node))
        except GLib.Error:
            roles['exception'] += 1
    print(dict(roles), file=__import__('sys').stderr)
    return match

Atspi.init()
for _ in range(3):
    match = check()
    if match.startswith("focused"):
        break
    time.sleep(0.7)
print(match)
