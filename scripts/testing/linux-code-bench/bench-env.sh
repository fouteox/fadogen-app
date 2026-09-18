. ~/.cargo/env
# getcap lives in /usr/sbin, which the PATH of a Debian user leaves out (issue #207).
export PATH=$PATH:/usr/sbin
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
export FADOGEN_DISPOSABLE_LINUX_BENCH=1
export FADOGEN_LINUX_BENCH_DATA=$HOME/fadogen-bench/app
export FADOGEN_LINUX_BENCH_PROJECT=$HOME/Sites/${BENCH_NAME:-benchmaria}
export FADOGEN_LINUX_BENCH_NAME=${BENCH_NAME:-benchmaria}
export FADOGEN_LINUX_BENCH_RELEASE=$HOME/fadogen-bench/release
bench_test() { cd ~/fadogen/src-tauri && cargo test --locked --lib "$1" -- --ignored --nocapture --exact 2>&1 | grep -v '^warning\|^note\|Compiling\|Finished\|Running'; }
