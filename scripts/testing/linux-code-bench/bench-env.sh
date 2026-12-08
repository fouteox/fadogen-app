. ~/.cargo/env
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
export FADOGEN_DISPOSABLE_LINUX_BENCH=1
export FADOGEN_LINUX_BENCH_DATA=$HOME/fadogen-bench/app
# The tree is ~/Sites/<name> unless BENCH_DIR names another directory.
export FADOGEN_LINUX_BENCH_PROJECT="$HOME/Sites/${BENCH_DIR:-${BENCH_NAME:-benchmaria}}"
export FADOGEN_LINUX_BENCH_NAME=${BENCH_NAME:-benchmaria}
export FADOGEN_LINUX_BENCH_PHP=${BENCH_PHP:-8.4}
export FADOGEN_LINUX_BENCH_OCTANE=${BENCH_OCTANE:-}
export FADOGEN_LINUX_BENCH_RELEASE=$HOME/fadogen-bench/release
# A failed test is recorded whatever its step keeps of the output, and the
# driver reads the record once the steps are over.
bench_failed() { echo "$1" >>~/fadogen-bench/failed-tests; }
bench_test() { cd ~/fadogen/src-tauri && { cargo test --locked --lib "$1" -- --ignored --nocapture --exact 2>&1 || bench_failed "$1"; } | grep -v '^warning\|^note\|Compiling\|Finished\|Running'; }
# Cuts the lines a step keeps of a test to a width once the test passed. A
# failed test keeps them whole, its error coming at the end of the line.
bench_cut() {
  bench_lines=$(cat)
  [ -n "$bench_lines" ] || return 0
  if printf '%s\n' "$bench_lines" | grep -q '^test result: ok'; then
    printf '%s\n' "$bench_lines" | cut -c1-"$1"
  else
    printf '%s\n' "$bench_lines"
  fi
}
