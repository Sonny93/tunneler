#!/usr/bin/env bash
# Install or update the tunneler daemon and the tunneler-ui window from this clone. Safe to run again.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
readonly ROOT
readonly BIN_DIR="${CARGO_HOME:-$HOME/.cargo}/bin"
readonly OS_RELEASE="${TUNNELER_OS_RELEASE:-/etc/os-release}"
readonly REQUIRED_TOOLS=(cargo pnpm node pkg-config cc)
readonly REQUIRED_LIBRARIES=(webkit2gtk-4.1 ayatana-appindicator3-0.1 openssl librsvg-2.0)
readonly TAURI_FEATURE="tauri/custom-protocol"
readonly RESTART_ATTEMPTS=20
readonly DEBIAN_PACKAGES="build-essential pkg-config libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev"
readonly ARCH_PACKAGES="base-devel pkgconf webkit2gtk-4.1 xdotool openssl libayatana-appindicator librsvg"
readonly TAURI_PREREQUISITES_URL="https://v2.tauri.app/start/prerequisites/#linux"

daemon_was_running=false

fail() {
  echo "error: $*" >&2
  exit 1
}

require_linux() {
  [[ "$(uname -s)" == "Linux" ]] || fail "this script installs on Linux only."
}

read_os_release_ids() {
  [[ -r "$OS_RELEASE" ]] || return 0
  # shellcheck disable=SC1090
  (. "$OS_RELEASE" && echo "${ID:-} ${ID_LIKE:-}")
}

print_install_command() {
  local ids
  ids="$(read_os_release_ids)"
  case " $ids " in
    *" debian "* | *" ubuntu "*) echo "  sudo apt install $DEBIAN_PACKAGES" ;;
    *" arch "*) echo "  sudo pacman -S --needed $ARCH_PACKAGES" ;;
    *) echo "  Install the Tauri 2 Linux prerequisites: $TAURI_PREREQUISITES_URL" ;;
  esac
}

list_missing_tools() {
  local tool
  for tool in "${REQUIRED_TOOLS[@]}"; do
    command -v "$tool" > /dev/null || echo "$tool"
  done
}

has_xdo_header() {
  printf '#include <xdo.h>\n' | cc -E -x c - > /dev/null 2>&1
}

list_missing_libraries() {
  local library
  for library in "${REQUIRED_LIBRARIES[@]}"; do
    pkg-config --exists "$library" || echo "$library"
  done
  has_xdo_header || echo "xdo.h (libxdo)"
}

indent_lines() {
  local line
  while IFS= read -r line; do
    echo "  $line"
  done <<< "$1"
}

check_tools() {
  local missing
  missing="$(list_missing_tools)"
  [[ -z "$missing" ]] && return 0
  echo "error: missing tools:" >&2
  indent_lines "$missing" >&2
  echo "Install them (rustup, and mise install for node and pnpm), then run this script again." >&2
  exit 1
}

check_libraries() {
  local missing
  missing="$(list_missing_libraries)"
  [[ -z "$missing" ]] && return 0
  echo "error: missing system libraries:" >&2
  indent_lines "$missing" >&2
  echo "Install them, then run this script again:" >&2
  print_install_command >&2
  exit 1
}

resolve_git_path() {
  (cd "$ROOT" && cd "$(git rev-parse "$1")" && pwd -P)
}

is_linked_worktree() {
  [[ "$(resolve_git_path --git-dir)" != "$(resolve_git_path --git-common-dir)" ]]
}

is_main_branch() {
  [[ "$(git -C "$ROOT" symbolic-ref --short -q HEAD || true)" == "main" ]]
}

warn_checkout() {
  if is_linked_worktree || ! is_main_branch; then
    echo "warning: installing from $ROOT (linked worktree or branch other than main)." >&2
  fi
}

build_frontend() {
  (cd "$ROOT/app" && pnpm install --frozen-lockfile && pnpm build)
}

build_programs() {
  (cd "$ROOT" && env -u RUSTUP_TOOLCHAIN cargo build --release --locked -p tunneler)
  (cd "$ROOT" && env -u RUSTUP_TOOLCHAIN cargo build --release --locked -p tunneler-ui \
    --features "$TAURI_FEATURE")
}

is_daemon_running() {
  [[ -x "$BIN_DIR/tunneler" ]] && "$BIN_DIR/tunneler" status --json > /dev/null 2>&1
}

stop_running_daemon() {
  is_daemon_running || return 0
  daemon_was_running=true
  "$BIN_DIR/tunneler" quit --yes
}

install_programs() {
  (cd "$ROOT" && env -u RUSTUP_TOOLCHAIN cargo install --path crates/tunneler \
    --locked --target-dir "$ROOT/target")
  (cd "$ROOT" && env -u RUSTUP_TOOLCHAIN cargo install --path app/src-tauri \
    --features "$TAURI_FEATURE" --locked --target-dir "$ROOT/target")
}

install_menu_entry() {
  "$BIN_DIR/tunneler" desktop-entry install
}

has_graphical_session() {
  [[ -n "${DBUS_SESSION_BUS_ADDRESS:-}" ]]
}

wait_for_daemon() {
  local attempt
  for ((attempt = 0; attempt < RESTART_ATTEMPTS; attempt++)); do
    "$BIN_DIR/tunneler" status --json > /dev/null 2>&1 && return 0
    sleep 0.5
  done
  return 1
}

restart_daemon() {
  [[ "$daemon_was_running" == true ]] || return 0
  if ! has_graphical_session; then
    echo "The daemon was stopped. Start it from a graphical session with: $BIN_DIR/tunneler daemon"
    return 0
  fi
  setsid -f "$BIN_DIR/tunneler" daemon > /dev/null 2>&1 < /dev/null
  wait_for_daemon || fail "the daemon did not answer after the restart. Start it with: $BIN_DIR/tunneler daemon"
}

describe_outcome() {
  local version
  version="$("$BIN_DIR/tunneler" --version 2> /dev/null || echo "tunneler")"
  if [[ "$daemon_was_running" != true ]]; then
    echo "Done: $version installed in $BIN_DIR."
  elif has_graphical_session; then
    echo "Done: $version installed in $BIN_DIR, daemon restarted."
  else
    echo "Done: $version installed in $BIN_DIR, daemon stopped (see the command above)."
  fi
}

require_linux
check_tools
check_libraries
warn_checkout
build_frontend
build_programs
stop_running_daemon
install_programs
install_menu_entry
restart_daemon
describe_outcome
