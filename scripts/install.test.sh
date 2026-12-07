#!/usr/bin/env bash
# Tests for install.sh: the build tools and the daemon are replaced by fake programs that log their calls.
# shellcheck disable=SC2016  # the fake programs are single-quoted on purpose: they expand when they run
set -euo pipefail

SCRIPTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
readonly SCRIPTS_DIR
readonly INSTALL_SCRIPT="$SCRIPTS_DIR/install.sh"

failures=0
sandbox=""
output=""
exit_code=0

write_fake() {
  local path="$1" body="$2"
  printf '#!/usr/bin/env bash\n%s\n' "$body" > "$path"
  chmod +x "$path"
}

write_os_release() {
  printf 'ID=%s\nID_LIKE="%s"\n' "$1" "${2:-}" > "$sandbox/os-release"
}

setup_sandbox() {
  sandbox="$(mktemp -d)"
  mkdir -p "$sandbox/fakes" "$sandbox/home/.cargo/bin"
  : > "$sandbox/calls.log"
  write_os_release debian
  write_fake "$sandbox/fakes/pkg-config" '[[ "$2" != "${FAKE_MISSING_LIBRARY:-}" ]]'
  write_fake "$sandbox/fakes/cc" '[[ -z "${FAKE_MISSING_XDO:-}" ]]'
  write_fake "$sandbox/fakes/node" 'exit 0'
  write_fake "$sandbox/fakes/pnpm" 'echo "pnpm $*" >> "$FAKE_LOG"'
  write_fake "$sandbox/fakes/cargo" '
echo "cargo $*" >> "$FAKE_LOG"
[[ "$1" == build && -n "${FAKE_BUILD_FAILS:-}" ]] && exit 101
exit 0'
  write_fake "$sandbox/home/.cargo/bin/tunneler" '
case "$1" in
  status) [[ -e "$FAKE_STATE/running" ]] ;;
  quit) echo "tunneler $*" >> "$FAKE_LOG"; rm -f "$FAKE_STATE/running" ;;
  daemon) echo "tunneler daemon" >> "$FAKE_LOG"; touch "$FAKE_STATE/running" ;;
  desktop-entry) echo "tunneler desktop-entry $*" >> "$FAKE_LOG" ;;
  --version) echo "tunneler 9.9.9" ;;
esac'
}

set_daemon_running() {
  touch "$sandbox/running"
}

run_install() {
  exit_code=0
  output="$(
    env -u DBUS_SESSION_BUS_ADDRESS "$@" \
      HOME="$sandbox/home" CARGO_HOME="$sandbox/home/.cargo" PATH="$sandbox/fakes:$PATH" \
      FAKE_LOG="$sandbox/calls.log" FAKE_STATE="$sandbox" \
      TUNNELER_OS_RELEASE="$sandbox/os-release" \
      bash "$INSTALL_SCRIPT" 2>&1
  )" || exit_code=$?
}

call_position() {
  grep -n -m1 -- "$1" "$sandbox/calls.log" | cut -d: -f1
}

has_call() {
  grep -q -- "$1" "$sandbox/calls.log"
}

assert() {
  local description="$1"
  shift
  if "$@"; then
    return 0
  fi
  echo "    failed: $description"
  failures=$((failures + 1))
}

output_contains() {
  [[ "$output" == *"$1"* ]]
}

exited_with() {
  [[ "$exit_code" -eq "$1" ]]
}

ran_before() {
  local first second
  first="$(call_position "$1")"
  second="$(call_position "$2")"
  [[ -n "$first" && -n "$second" && "$first" -lt "$second" ]]
}

lacks_call() {
  ! has_call "$1"
}

run_test() {
  local name="$1"
  echo "- $name"
  setup_sandbox
  "$name"
  rm -rf "$sandbox"
}

should_print_the_apt_command_and_build_nothing_when_a_library_is_missing_on_debian() {
  run_install FAKE_MISSING_LIBRARY=openssl
  assert "exits with 1" exited_with 1
  assert "names the library" output_contains "openssl"
  assert "prints the apt command" output_contains "sudo apt install build-essential"
  assert "runs no build" lacks_call "cargo"
  assert "runs no pnpm" lacks_call "pnpm"
}

should_print_the_pacman_command_when_a_library_is_missing_on_arch() {
  write_os_release arch
  run_install FAKE_MISSING_LIBRARY=librsvg-2.0
  assert "exits with 1" exited_with 1
  assert "prints the pacman command" output_contains "sudo pacman -S --needed base-devel"
  assert "never calls sudo" lacks_call "sudo"
}

should_report_the_missing_xdo_header() {
  run_install FAKE_MISSING_XDO=1
  assert "exits with 1" exited_with 1
  assert "names the header" output_contains "xdo.h"
  assert "runs no build" lacks_call "cargo"
}

should_install_nothing_and_leave_the_daemon_alone_when_the_build_fails() {
  set_daemon_running
  run_install FAKE_BUILD_FAILS=1
  assert "exits with a failure" exited_with 101
  assert "runs no cargo install" lacks_call "cargo install"
  assert "does not quit the daemon" lacks_call "tunneler quit"
  assert "keeps the daemon running" test -e "$sandbox/running"
}

should_stop_the_daemon_before_installing_and_restart_it_in_a_graphical_session() {
  set_daemon_running
  run_install DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent
  assert "exits with 0" exited_with 0
  assert "quits with --yes" has_call "tunneler quit --yes"
  assert "quits before installing" ran_before "tunneler quit" "cargo install"
  assert "relaunches after installing" ran_before "cargo install" "tunneler daemon"
  assert "installs the menu entry" has_call "desktop-entry install"
  assert "reports the restart" output_contains "daemon restarted"
}

should_stop_the_daemon_and_print_the_command_without_a_graphical_session() {
  set_daemon_running
  run_install
  assert "exits with 0" exited_with 0
  assert "quits the daemon" has_call "tunneler quit"
  assert "does not relaunch" lacks_call "tunneler daemon"
  assert "prints the command" output_contains "tunneler daemon"
}

should_neither_quit_nor_start_a_daemon_that_was_not_running() {
  run_install DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent
  assert "exits with 0" exited_with 0
  assert "installs both programs" test "$(grep -c "cargo install" "$sandbox/calls.log")" -eq 2
  assert "does not quit" lacks_call "tunneler quit"
  assert "does not start the daemon" lacks_call "tunneler daemon"
}

echo "install.sh"
run_test should_print_the_apt_command_and_build_nothing_when_a_library_is_missing_on_debian
run_test should_print_the_pacman_command_when_a_library_is_missing_on_arch
run_test should_report_the_missing_xdo_header
run_test should_install_nothing_and_leave_the_daemon_alone_when_the_build_fails
run_test should_stop_the_daemon_before_installing_and_restart_it_in_a_graphical_session
run_test should_stop_the_daemon_and_print_the_command_without_a_graphical_session
run_test should_neither_quit_nor_start_a_daemon_that_was_not_running

if [[ "$failures" -gt 0 ]]; then
  echo "$failures assertion(s) failed"
  exit 1
fi
echo "all passed"
