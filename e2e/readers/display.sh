set -eu
test "$FADOGEN_E2E_READERS" = 1
export GTK_A11Y=atspi
unset NO_AT_BRIDGE
dbus-update-activation-environment DISPLAY XAUTHORITY
gsettings set org.gnome.desktop.interface toolkit-accessibility true
gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus --method org.a11y.Bus.GetAddress >/dev/null
gsettings set org.gnome.desktop.a11y.applications screen-reader-enabled true
gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus --method org.freedesktop.DBus.Properties.Set org.a11y.Status IsEnabled '<true>' || true
export AT_SPI_BUS_ADDRESS="$(gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus --method org.a11y.Bus.GetAddress | cut -d"'" -f2)"
grep -hE 'SPEECH OUTPUT|SPEECH:|SPEECH DISPATCHER:|def speak\(' /usr/lib/python3/dist-packages/orca/{speech,speechdispatcherfactory}.py |head -12 || true
pulseaudio --start --exit-idle-time=-1 || true
speech-dispatcher -d || true
openbox --sm-disable >/dev/null 2>&1 &
sleep 2
dpkg-query -W libwebkit2gtk-4.1-0 orca

test "$RUNNER_ENVIRONMENT" = github-hosted
/usr/bin/python3 -B e2e/readers/plain.py &
app=$!
sleep 4
readerlog="$(mktemp)"
orca --replace --debug-file "$readerlog" >/dev/null 2>&1 &
reader=$!
sleep 8
win=$(xdotool search --onlyvisible --name '^Reader form$' |head -1)
xdotool windowminimize "$win"
sleep 1
xdotool windowactivate --sync "$win"
xdotool windowfocus "$win"
sleep 1
for key in Tab Return Tab Tab Tab Tab Escape; do
  test "$(xdotool getactivewindow getwindowname)" = "Reader form"
  echo "FORM key $key"
  xdotool key "$key"
  sleep 2
done
kill -TERM "$reader" || true
sleep 3
/usr/bin/python3 - "$readerlog" <<'PY'
import sys
lines = [line.lower() for line in open(sys.argv[1],errors="replace") if 'SPEECH OUTPUT:' in line]
print('FORM speech',len(lines))
for text in ['manage processes','process name','command','port','serve on the project domain','save']:
    print('FORM announcement', text, any(text in line for line in lines))
PY
wait "$app"
