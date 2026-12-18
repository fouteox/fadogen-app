set -eu
test "$RUNNER_ENVIRONMENT" = github-hosted
test "$GITHUB_REF" = refs/heads/codex/qa-multimon
test "$GITHUB_EVENT_NAME" = workflow_dispatch
test "$FADOGEN_DISPOSABLE_E2E" = 1
export DISPLAY=:113 GDK_BACKEND=x11
export XAUTHORITY="$(mktemp)"
xauth -f "$XAUTHORITY" add "$DISPLAY" . "$(mcookie)"
temp="$(mktemp -d)"
sudo install -m 0644 e2e/screens/xorg.conf /etc/X11/fadogen-displays.conf
/usr/lib/xorg/Xorg "$DISPLAY" -noreset -novtswitch -sharevts -nolisten tcp -auth "$XAUTHORITY" -config fadogen-displays.conf -logfile "$temp/Xorg.log" >"$temp/console" 2>&1 &
server=$!
trap 'kill "$server" || true' EXIT
for i in {1..60}; do if xrandr -q >"$temp/setup" 2>/dev/null; then break; fi; sleep .2; done
if ! xrandr -q; then cat "$temp/console"; tail -50 "$temp/Xorg.log"; exit 1;fi
for name in QA1280 QA1440 QA1920;do xrandr --addmode DUMMY1 "$name";done
xrandr --output DUMMY0 --primary --mode QA1440 --pos 0x0 --output DUMMY1 --mode QA1920 --pos 1440x120
xrandr --listactivemonitors
dbus-update-activation-environment DISPLAY XAUTHORITY
openbox --sm-disable >"$temp/wm" 2>&1 &
sleep 2
/usr/bin/python3 -B e2e/screens/monitors.py
if [ "$1" = suite ];then vp run e2e;fi
