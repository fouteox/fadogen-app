"""Desktop accessibility check with only GTK, WebKit and the system screen reader."""
import gi
import os

assert os.environ["RUNNER_ENVIRONMENT"] == "github-hosted"
assert os.environ["GITHUB_REF"] == "refs/heads/codex/edge-readers"
gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import Gtk, WebKit2, GLib

win = Gtk.Window(title="Reader form")
view = WebKit2.WebView()
win.set_default_size(700, 500)
win.add(view)
view.connect("web-process-terminated", lambda v, reason: print("FORM terminated", reason.value_nick, flush=True))
view.connect("notify::title", lambda v, prop: print("FORM focus", v.get_title(), flush=True))
view.load_html("""
<html lang="en"><title>ready</title><body>
<button id="open">Manage processes</button>
<dialog id="editor" aria-label="Manage processes">
  <form method="dialog">
  <label>Process name <input id="name" autofocus></label>
  <label>Command <input id="command"></label>
  <label>Port <input id="port" inputmode="numeric"></label>
  <label><input id="domain" type="checkbox">Serve on the project domain</label>
  <button id="submit">Save</button>
  </form>
</dialog>
<script>
document.getElementById('open').onclick=()=>document.getElementById('editor').showModal()
document.addEventListener('focusin',event=>document.title=event.target.id)
</script></body></html>
""", None)
win.show_all()
view.grab_focus()
GLib.timeout_add_seconds(55, Gtk.main_quit)
Gtk.main()
