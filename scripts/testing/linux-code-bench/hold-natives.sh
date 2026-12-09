#!/bin/bash
# Starts the test that installs and holds the native services, and waits for it.
. ~/bench-env.sh
export FADOGEN_LINUX_BENCH_NATIVES=$1
holder=~/fadogen-bench/holder.log
rm -f ~/fadogen-bench/release
cd ~/fadogen/src-tauri
nohup cargo test --locked --lib commands::services::mode::linux_bench_tests::linux_bench_holds_the_native_services -- --ignored --nocapture --exact > "$holder" 2>&1 < /dev/null &
for i in $(seq 1 240); do grep -q 'natives held\|panicked\|FAILED' "$holder" && break; sleep 5; done
grep '\[bench\] \(php\|native\|natives\|log\)' "$holder" | cut -c1-300
# A panic carries its message on the lines after its location, issue #503.
if grep -q 'panicked' "$holder"; then
  sleep 2
  grep -A 6 'panicked' "$holder"
fi
grep -q 'natives held' "$holder" || bench_failed "commands::services::mode::linux_bench_tests::linux_bench_holds_the_native_services"
