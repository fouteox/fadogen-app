set -eu
[ "$RUNNER_ENVIRONMENT" = github-hosted ]
[ "$GITHUB_REF" = refs/heads/codex/edge-vohost ]
dir=/private/tmp/fg-ci
mkdir -p "$dir"/FadogenAudit.app/Contents/MacOS
cp vo/Info.plist "$dir"/FadogenAudit.app/Contents/
swiftc vo/ocr.swift -o "$dir/ocr"
swiftc vo/check.swift -o "$dir/check"
swiftc vo/desktop.swift -o "$dir"/FadogenAudit.app/Contents/MacOS/FadogenAudit
cd "$dir"
codesign --force --sign - FadogenAudit.app
./check inspect
open -n --stdout "$dir/log" --stderr "$dir/stderr" FadogenAudit.app
trap 'cat log stderr /tmp/dev.log | tail -50' EXIT
for i in {1..25};do [ ! -f ready ] || break;sleep 1;done
test -f ready
./check inspect
./check toggle
sleep 3
./check inspect
./check accept
sleep 3
./check enable
system_profiler SPAudioDataType | grep -Ei 'devices|default output|speakers' || true
if ! ./check inspect | grep 'VO true';then
  open /System/Library/CoreServices/VoiceOver.app
  sleep 2
  ./check enable
fi
sleep 2
./check inspect
open FadogenAudit.app
sleep 1
./check inspect
sleep 1
touch start
prev=wait
for i in {1..150};do
  current=$(cat stage 2>/dev/null || echo wait)
  if [ "$current" = done ];then break;fi
  if [ "$current" != "$prev" ];then
    prev=$current
    echo "$current"
    if [ "$current" = esc ];then ./check esc;continue;fi
    if [ "$current" = direct ];then ./check accept;fi
    for shot in {01..10};do
       screencapture -x "$dir/$current-$shot.png" || true
       sleep 0.21
    done
    ./check phrase
    touch "$current"
  fi
  sleep 0.3
done
./check inspect
if ./check inspect | grep 'VO true';then ./check toggle;fi

./ocr *.png
