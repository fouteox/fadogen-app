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

vp run e2e
