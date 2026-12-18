set -eu
test "$RUNNER_ENVIRONMENT" = github-hosted
test "$GITHUB_REF" = refs/heads/codex/qa-multimon
test "$GITHUB_EVENT_NAME" = workflow_dispatch
test "$FADOGEN_DISPOSABLE_E2E" = 1
export XDG_RUNTIME_DIR="$(mktemp -d)"
export WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_HEADLESS_OUTPUTS=2
export XDG_SESSION_TYPE=wayland GDK_BACKEND=wayland
export WEBKIT_DISABLE_DMABUF_RENDERER=1
unset DISPLAY
cat > "$XDG_RUNTIME_DIR/sway.conf" <<'CONF'
xwayland disable
output HEADLESS-1 mode 1440x900 position 0 0 scale 1
output HEADLESS-2 mode 2560x1600 position 1440 0 scale 2
default_border none
default_floating_border none
focus_follows_mouse no
for_window [title="^Fadogen$"] floating enable, move position center
CONF
sway -c "$XDG_RUNTIME_DIR/sway.conf" > "$XDG_RUNTIME_DIR/sway.log" 2>&1 &
wm=$!
trap 'kill "$wm" || true' EXIT
for i in {1..60};do
  SWAYSOCK="$(find "$XDG_RUNTIME_DIR" -type s -name 'sway-ipc*.sock' -print -quit)"
  WAYLAND_DISPLAY="$(find "$XDG_RUNTIME_DIR" -type s -name 'wayland-*' -printf '%f' -quit)"
  if [ -n "$SWAYSOCK" ] && [ -n "$WAYLAND_DISPLAY" ];then break;fi
  sleep .2
done
export SWAYSOCK WAYLAND_DISPLAY
if [ -z "$SWAYSOCK" ];then tail -30 "$XDG_RUNTIME_DIR/sway.log";exit 1;fi
sleep 1
swaymsg -t get_outputs
dbus-update-activation-environment WAYLAND_DISPLAY XDG_RUNTIME_DIR XDG_SESSION_TYPE
/usr/bin/python3 -B - <<'PY'
import gi
gi.require_version("Gdk","3.0")
from gi.repository import Gdk
Gdk.init([])
display=Gdk.Display.get_default()
screens=[display.get_monitor(i) for i in range(display.get_n_monitors())]
outputs=sorted((m.get_geometry().x,m.get_geometry().width,m.get_geometry().height,m.get_scale_factor()) for m in screens)
print("GDK_SCALES",outputs)
assert outputs==[(0,1440,900,1),(1440,1280,800,2)]
PY
if [ "$1" = suite ];then
  wtype -s 280000 &
  sleep 1
  vp run e2e
fi
