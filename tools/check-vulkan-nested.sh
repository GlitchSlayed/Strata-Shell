#!/usr/bin/env bash
# No inherited Wayland socket, display, system bus or desktop settings.
# The GL headless backend supports real DMA-BUF clients without DRM master.
set -eu
cd "$(dirname "$0")/.."
case "${VK_DRIVER_FILES:-}" in
    ''|*:*) echo 'Set VK_DRIVER_FILES to one absolute ICD manifest.' >&2; exit 2 ;;
esac
[[ $VK_DRIVER_FILES = /* && -r $VK_DRIVER_FILES ]] || {
    echo 'Set VK_DRIVER_FILES to one readable absolute ICD manifest.' >&2; exit 2
}
if [[ $# -gt 1 || ( $# -eq 1 && $1 != --bridge ) ]]; then
    echo "Usage: $0 [--bridge]" >&2
    exit 2
fi
bin=${STRATA_SHELL_BIN:-${CARGO_TARGET_DIR:-target}/debug/strata-shell}
[[ -x $bin ]] || { echo 'Build strata-shell with --features vulkan first.' >&2; exit 2; }
for tool in weston dbus-run-session timeout; do
    command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 2; }
done
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET DBUS_SESSION_BUS_ADDRESS AT_SPI_BUS_ADDRESS
export DBUS_SYSTEM_BUS_ADDRESS=unix:path=/nonexistent/strata-test-system-bus
export GSETTINGS_BACKEND=memory
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
trap 'rm -rf -- "$XDG_RUNTIME_DIR"' EXIT
export HOME="$XDG_RUNTIME_DIR/home" XDG_CONFIG_DIRS="$XDG_RUNTIME_DIR/system-config"
export XDG_CONFIG_HOME="$XDG_RUNTIME_DIR/config" XDG_CACHE_HOME="$XDG_RUNTIME_DIR/cache"
export XDG_DATA_HOME="$XDG_RUNTIME_DIR/data" XDG_STATE_HOME="$XDG_RUNTIME_DIR/state"
mkdir -p "$HOME" "$XDG_CONFIG_DIRS" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME"

dbus-run-session -- bash -s -- "$bin" "$@" <<'SESSION'
set -eu
bin=$1
tmp=$XDG_RUNTIME_DIR
cleanup() {
    for pid in ${strata:-} ${weston:-}; do
        kill "$pid" 2>/dev/null || :
        wait "$pid" 2>/dev/null || :
    done
}
trap cleanup EXIT
wait_for_socket() {
    local pid=$1 log=$2 socket=${3:-}
    for _ in {1..200}; do
        kill -0 "$pid" 2>/dev/null || break
        if [[ -z $socket && -f $log ]]; then
            socket=$(awk '/^Strata Wayland socket:/ {print $4; exit}' "$log")
        fi
        if [[ -n $socket && -S $tmp/$socket ]]; then
            export WAYLAND_DISPLAY=$socket
            return
        fi
        sleep 0.05
    done
    cat "$log" >&2
    echo 'Test compositor did not open its private socket.' >&2
    exit 1
}
check() {
    local log="$tmp/client.log"
    if ! VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 \
        VK_LOADER_DEBUG=layer timeout 45s "$bin" --check-vulkan "$@" >"$log" 2>&1 ||
        ! grep -q 'Inserted device layer "VK_LAYER_KHRONOS_validation"' "$log" ||
        grep -Eq 'Validation Error|VUID-|SYNC-HAZARD-' "$log"; then
        cat "$log" >&2
        echo 'Vulkan test failed or validation was not inserted.' >&2
        exit 1
    fi
    grep -v '\[Vulkan Loader\]' "$log"
}
weston --no-config --backend=headless --renderer=gl --shell=kiosk-shell.so \
    --width=1280 --height=800 --socket=strata-wsi --idle-time=0 >"$tmp/weston.log" 2>&1 &
weston=$!
wait_for_socket "$weston" "$tmp/weston.log" strata-wsi
# This bus is private to dbus-run-session. Exercise both clients against
# Strata itself, not the user's compositor or a physical display.
"$bin" --shared-session-bus --quick-settings >"$tmp/host.log" 2>&1 &
strata=$!
wait_for_socket "$strata" "$tmp/host.log"
check --nested --composition
if [[ ${2:-} == --bridge ]]; then
    check --bridge
fi
SESSION
