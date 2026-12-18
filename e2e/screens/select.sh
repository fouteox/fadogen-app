set -eu
case "$QA_BACKEND" in
  x11) exec bash e2e/screens/start.sh "$1";;
  wayland) exec bash e2e/screens/wayland.sh "$1";;
  *) exit 1;;
esac
