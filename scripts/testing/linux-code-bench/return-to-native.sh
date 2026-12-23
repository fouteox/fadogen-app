#!/bin/bash
# Usage: BENCH_NAME=<name> return-to-native.sh
# The way back of a project whose data lives in native instances. The gesture
# only writes to instances its own process runs, and starts the ones it needs:
# the holder gives them up first, stopped as a quit of the app stops them, and
# holds them again for the native reads that follow. Prints what the test says.
set -u
. ~/bench-env.sh
holder=~/fadogen-bench/holder.log
touch "$FADOGEN_LINUX_BENCH_RELEASE"
for _ in $(seq 1 60); do grep -q '^test result' "$holder" && break; sleep 1; done
grep -q '^test result: ok' "$holder" || bench_failed "the holder releases the native services before the return of $BENCH_NAME"
bench_test commands::services::mode::linux_bench_tests::linux_bench_returns_to_native
bash ~/hold-natives.sh >/tmp/hold.out 2>&1
