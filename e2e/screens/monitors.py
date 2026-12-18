"""Measure the native GTK monitor containing the test window in a disposable session."""
import os
import json
import sys
import gi

assert os.environ["RUNNER_ENVIRONMENT"] == "github-hosted"
assert os.environ["GITHUB_REF"] == "refs/heads/codex/qa-multimon"
gi.require_version("Gdk", "3.0")
gi.require_version("GdkX11", "3.0")
from gi.repository import Gdk, GdkX11

Gdk.init([])
display = Gdk.Display.get_default()
assert display is not None

def rect(box):
    return [box.x,box.y,box.width,box.height]

def describe(monitor):
    return dict(rect=rect(monitor.get_geometry()),primary=monitor.is_primary(),scale=monitor.get_scale_factor(),work=rect(monitor.get_workarea()))

result=dict(monitors=[describe(display.get_monitor(i)) for i in range(display.get_n_monitors())])
if len(sys.argv)>1:
    window = GdkX11.X11Window.foreign_new_for_display(display,int(sys.argv[1]))
    assert window is not None
    result.update(display=describe(display.get_monitor_at_window(window)),frame=rect(window.get_frame_extents()))
print(json.dumps(result),flush=True)
if len(sys.argv)==1:
    assert sorted(m['rect'] for m in result['monitors']) == [[0,0,1440,900],[1440,120,1920,1080]]
