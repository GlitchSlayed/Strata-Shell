#!/usr/bin/env bash
# Run from the repository root with a Vulkan-enabled strata-shell and damage-client.
set -euo pipefail
export STRATA_PICKER_SHELL=$(realpath -e "${1:?expected shell, damage-client, results directory and optional scale}")
client=$(realpath -e "$2")
mkdir "$3"
dest=$(realpath "$3")
unset WAYLAND_DISPLAY WAYLAND_SOCKET DISPLAY DBUS_SESSION_BUS_ADDRESS AT_SPI_BUS_ADDRESS
export DBUS_SYSTEM_BUS_ADDRESS=unix:path=/nonexistent/strata-test-system-bus GIO_USE_VFS=local GSETTINGS_BACKEND=memory
tmp=$(mktemp -d)
export XDG_RUNTIME_DIR="$tmp" HOME="$tmp/home" WAYLAND_DISPLAY=picker-test
export XDG_CACHE_HOME="$tmp/cache" XDG_DATA_HOME="$tmp/data" XDG_STATE_HOME="$tmp/state" XDG_CONFIG_HOME="$tmp/config"
mkdir "$HOME"
cleanup() {
    if [[ -n ${pid:-} ]]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" || true
    fi
    rm -rf -- "$tmp"
}
trap cleanup EXIT
cc -shared -fPIC -DSTRATA_TEST_KEYBOARD_ONLY tools/profiling/weston-input.c -o "$tmp/input.so" $(pkg-config --cflags --libs libweston-15)
printf '%s\n' '#!/bin/bash' 'exec "$STRATA_PICKER_SHELL" --vulkan-sampled-present "$@"' >"$tmp/shell"
chmod +x "$tmp/shell"
(cd "$tmp"; export STRATA_LOCK_TEST=1; exec weston --debug --no-config --backend=headless --renderer=gl \
    --shell=kiosk-shell.so --modules="$tmp/input.so" --width=1280 --height=800 \
    --socket="$WAYLAND_DISPLAY" --idle-time=0) >"$dest/weston.log" 2>&1 &
pid=$!
for i in {1..100}; do test -p "$tmp/input.pipe" && break; sleep .05; done
test -p "$tmp/input.pipe"
dbus-run-session -- timeout 90s python3 -B tools/profiling/verify-picker-damage.py "$tmp/shell" "$client" "$dest" "${4:-1.25}"
