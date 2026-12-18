set -eu
test "$FADOGEN_E2E_READERS" = 1
export GTK_A11Y=atspi
unset NO_AT_BRIDGE
dbus-update-activation-environment DISPLAY XAUTHORITY
gsettings set org.gnome.desktop.interface toolkit-accessibility true
gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus --method org.a11y.Bus.GetAddress >/dev/null
openbox --sm-disable >/dev/null 2>&1 &
sleep 2
vp run e2e
