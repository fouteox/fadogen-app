#!/bin/bash
# Starts the test that installs and holds the native services, and waits for it.
. ~/bench-env.sh
export FADOGEN_LINUX_BENCH_NATIVES=$1
rm -f ~/fadogen-bench/release
cd ~/fadogen/src-tauri
nohup cargo test --locked --lib commands::services::mode::linux_bench_tests::linux_bench_holds_the_native_services -- --ignored --nocapture --exact > ~/fadogen-bench/holder.log 2>&1 < /dev/null &
for i in $(seq 1 240); do grep -q 'natives held\|panicked\|FAILED' ~/fadogen-bench/holder.log && break; sleep 5; done
grep '\[bench\] \(php\|native\|natives\|log\)\|panicked' ~/fadogen-bench/holder.log | cut -c1-300
