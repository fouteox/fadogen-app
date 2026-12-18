"""Check only the description of the focused port field on the disposable desktop."""
import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib

Atspi.init()
nodes = [Atspi.get_desktop(0)]
seen = set()
while nodes and len(seen) < 2000:
    node=nodes.pop()
    if node is None or node in seen: continue
    seen.add(node)
    try:
        if node.get_name() == 'Port' and node.get_state_set().contains(Atspi.StateType.FOCUSED):
            if '65535' in (node.get_description() or ''):
                print("present")
                break
        nodes.extend(node.get_child_at_index(i) for i in range(node.get_child_count()))
    except GLib.Error:
        pass
