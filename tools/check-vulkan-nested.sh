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
bridge=no
if [[ ${1:-} == --bridge ]]; then
    bridge=yes
    shift
fi
client=
node=
keyboard_test=no
if [[ ( ${1:-} == --switcher-lock || ${1:-} == --indicator ) && $# == 1 ]]; then
    keyboard_test=$1
    set -- --client-lock
fi
pixels=no
if [[ ${1:-} == --client-cursors && $bridge == no && $# == 1 ]]; then
    pixels=cursors
    shift
    pkg-config --exists libweston-15 || { echo 'Cursor test requires libweston-15 headers.' >&2; exit 2; }
elif [[ ( ${1:-} == --client-pixels || ${1:-} == --client-scales || ${1:-} == --client-lock ) && $bridge == no ]]; then
    pixels=yes
    if [[ $1 == --client-scales ]]; then pixels=scales; fi
    if [[ $1 == --client-lock ]]; then
        pixels=lock
        pkg-config --exists libweston-15 wayland-client || { echo 'Lock check requires libweston-15 and Wayland client headers.' >&2; exit 2; }
    fi
    shift
    command -v weston-screenshooter >/dev/null || { echo 'Missing weston-screenshooter' >&2; exit 2; }
    python3 -B -c 'from PIL import Image, ImageChops'
fi
if (( $# )); then
    if [[ $# != 2 || $1 != --render-node || ! $2 =~ ^/dev/dri/renderD[0-9]+$ || ! -c $2 ]]; then
        echo "Usage: $0 [--bridge | --client-pixels | --client-scales | --client-cursors | --client-lock | --switcher-lock | --indicator] [--render-node /dev/dri/renderD…]" >&2
        exit 2
    fi
    node=$2
fi
if [[ ( $pixels == scales || $pixels == lock ) && $keyboard_test == no && -z $node ]]; then
    echo '--client-scales and --client-lock require --render-node /dev/dri/renderD…' >&2
    exit 2
fi
if [[ $keyboard_test == no && ( -n $node || $pixels != no ) ]]; then
    client=${STRATA_SYNC_CLIENT_BIN:-${CARGO_TARGET_DIR:-target}/debug/examples/client-buffer-sync}
    [[ -x $client ]] || { echo 'Build the client-buffer-sync example first.' >&2; exit 2; }
fi
bin=${STRATA_SHELL_BIN:-${CARGO_TARGET_DIR:-target}/debug/strata-shell}
[[ -x $bin ]] || { echo 'Build strata-shell with --features vulkan first.' >&2; exit 2; }
for tool in weston dbus-run-session timeout; do
    command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 2; }
done
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET DBUS_SESSION_BUS_ADDRESS AT_SPI_BUS_ADDRESS
export DBUS_SYSTEM_BUS_ADDRESS=unix:path=/nonexistent/strata-test-system-bus
# Keep GLib's optional desktop services from mounting a GVfs directory in the
# throwaway runtime tree and racing teardown of the private bus.
export GSETTINGS_BACKEND=memory GIO_USE_VFS=local
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
trap 'rm -rf -- "$XDG_RUNTIME_DIR"' EXIT
export HOME="$XDG_RUNTIME_DIR/home" XDG_CONFIG_DIRS="$XDG_RUNTIME_DIR/system-config"
export XDG_CONFIG_HOME="$XDG_RUNTIME_DIR/config" XDG_CACHE_HOME="$XDG_RUNTIME_DIR/cache"
export XDG_DATA_HOME="$XDG_RUNTIME_DIR/data" XDG_STATE_HOME="$XDG_RUNTIME_DIR/state"
mkdir -p "$HOME" "$XDG_CONFIG_DIRS" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME"

dbus-run-session -- bash -s -- "$bin" "$bridge" "$client" "$node" "$pixels" "$keyboard_test" <<'SESSION'
set -eu
bin=$1
bridge=$2
client=$3
node=$4
pixels=$5
keyboard_test=$6
tmp=$XDG_RUNTIME_DIR
strata=
weston=
child=
cleanup() {
    for pid in ${child:-} ${strata:-} ${weston:-}; do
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
    if [[ ${STRATA_TEST_BRIDGE_RESIZE:-0} == 1 && ( $1 == --bridge || $1 == --sampled-bridge ) ]] &&
        ! grep -Eq '^Verified [1-9][0-9]* bridge resizes ' "$log"; then
        echo 'Bridge resize verification missing; rebuild the Vulkan binary.' >&2
        exit 1
    fi
    grep -v '\[Vulkan Loader\]' "$log"
}
weston_options=()
if [[ $pixels == cursors ]]; then
    # Compile only for this optional Weston 15 test. The private directory
    # and opt-in guard prevent this module from using another server's seat.
    cc -shared -fPIC tools/profiling/weston-cursor.c -o "$tmp/cursor.so" $(pkg-config --cflags --libs libweston-15)
    weston_options+=(--fake-seat --modules="$tmp/cursor.so")
elif [[ $pixels == lock ]]; then
    # Compile the existing private fixtures, never invoke a host locker.
    mkdir -m 700 "$tmp/fixture"
    xml=${STRATA_TEST_LOCK_XML:-$(pkg-config --variable=pkgdatadir wayland-protocols)/staging/ext-session-lock/ext-session-lock-v1.xml}
    wayland-scanner client-header "$xml" "$tmp/lock.h"
    wayland-scanner private-code "$xml" "$tmp/lock.c"
    cc -O2 -I"$tmp" tools/profiling/lock-idle-client.c "$tmp/lock.c" \
        $(pkg-config --cflags --libs wayland-client) -o "$tmp/fixture/swaylock"
    cc -shared -fPIC -DSTRATA_TEST_KEYBOARD_ONLY tools/profiling/weston-input.c -o "$tmp/input.so" $(pkg-config --cflags --libs libweston-15)
    weston_options+=(--debug --modules="$tmp/input.so")
elif [[ $pixels != no ]]; then
    weston_options+=(--debug)
fi
(
    if [[ $pixels == cursors || $pixels == lock ]]; then
        cd "$tmp"
        ulimit -c 0
        if [[ $pixels == lock ]]; then export STRATA_LOCK_TEST=1; else export STRATA_CURSOR_TEST=1; fi
    fi
    exec weston "${weston_options[@]}" --no-config --backend=headless --renderer=gl --shell=kiosk-shell.so \
        --width=1280 --height=800 --socket=strata-wsi --idle-time=0) >"$tmp/weston.log" 2>&1 &
weston=$!
wait_for_socket "$weston" "$tmp/weston.log" strata-wsi
if [[ $pixels != no ]]; then
    # This debug protocol is enabled only on the private, headless host. The
    # capture client never receives the real user's Wayland connection.
    cat >"$tmp/capture.sh" <<'CAPTURE'
set -eu
cd "$XDG_RUNTIME_DIR"
WAYLAND_DISPLAY=strata-wsi timeout 5s weston-screenshooter >/dev/null
set -- wayland-screenshot*.png
[[ $# == 1 && -s $1 ]]
cat -- "$1"
rm -- "$1"
CAPTURE
    mkdir -p "$XDG_CONFIG_HOME/strata-shell"
    printf '%s\n' '{"output_scale":1.0,"import_clocks":false}' >"$XDG_CONFIG_HOME/strata-shell/settings.json"
    if [[ $pixels != cursors && $pixels != lock ]]; then
        "$bin" --shared-session-bus --fullscreen >"$tmp/outer.log" 2>&1 &
        strata=$!
        wait_for_socket "$strata" "$tmp/outer.log"
    fi
    outer=$WAYLAND_DISPLAY
    modes=(gles:120:1.0 blit:120:1.0 sampled:120:1.0)
    if [[ $pixels == cursors ]]; then
        export WAYLAND_DEBUG=client
        modes=({gles,blit,sampled}:{120:1.0,150:1.25,180:1.5,210:1.75,240:2.0})
    elif [[ $pixels == scales ]]; then
        modes=(sampled:120:1.0 sampled:150:1.25 sampled:180:1.5 sampled:210:1.75 sampled:240:2.0)
    elif [[ $pixels == lock ]]; then
        modes+=(sampled:150:1.25 sampled:180:1.5 sampled:210:1.75 sampled:240:2.0)
    fi
    if [[ $keyboard_test != no ]]; then
        modes=({gles,sampled}:{120:1.0,150:1.25,180:1.5,210:1.75,240:2.0})
    fi
    for spec in "${modes[@]}"; do
        IFS=: read -r mode units scale <<< "$spec"
        config="$tmp/profile-$mode-$units"
        mkdir -p "$config/strata-shell"
        printf '{"output_scale":%s,"import_clocks":false}\n' "$scale" >"$config/strata-shell/settings.json"
        args=()
        churn_args=()
        launcher=(env)
        if [[ $pixels == scales && ${STRATA_TEST_NIGHT_LIGHT:-0} == 1 ]]; then
            printf '{"output_scale":%s,"import_clocks":false,"night_light":{"enabled":true,"kelvin":4000}}\n' \
                "$scale" >"$config/strata-shell/settings.json"
            churn_args+=(--night-light)
        fi
        if [[ $pixels == lock ]]; then
            printf '{"output_scale":%s,"import_clocks":false,"show_setup_hints":false,"shortcuts":{"screensaver":["F8","<Alt>F8"],"switch-windows":["<Alt>F7"],"screenshot":["F9","<Alt>F9"]}}\n' \
                "$scale" >"$config/strata-shell/settings.json"
            if [[ $keyboard_test != no && ${STRATA_TEST_NIGHT_LIGHT:-0} == 1 ]]; then
                sed -i 's/^{/{"night_light":{"enabled":true,"kelvin":1700},/' "$config/strata-shell/settings.json"
            fi
            mkdir -m 700 "$config/Pictures"
            printf 'XDG_PICTURES_DIR="%s/Pictures"\n' "$config" >"$config/user-dirs.dirs"
            mkfifo -m 600 "$config/commands"
            : >"$config/locker.log"
            launcher+=("PATH=$tmp/fixture:$PATH" "STRATA_TEST_LOCK_EVENTS=$config/locker.log"
                "STRATA_TEST_LOCK_COMMANDS=$config/commands" "STRATA_TEST_LOCK_ALPHA=all")
            churn_args+=(--session-lock)
        fi
        if [[ $keyboard_test != no || ( $pixels == lock && $keyboard_test == no &&
                $mode == sampled && ${STRATA_TEST_LOCK_INDICATOR:-0} == 1 ) ]]; then
            fixture="$PWD/tools/profiling/fixtures"
            test -x "$fixture/brightnessctl"
            printf '42\n' >"$tmp/level"
            launcher+=("PATH=$fixture:$tmp/fixture:$PATH")
        fi
        case "$mode" in
            blit) args+=(--vulkan-present);;
            sampled) args+=(--vulkan-sampled-present);;
        esac
        log="$config/desktop.log"
        WAYLAND_DISPLAY="$outer" XDG_CONFIG_HOME="$config" STRATA_PROFILE_FRAMES="$config/frames.csv" \
            VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation \
            VK_LAYER_VALIDATE_SYNC=1 VK_LOADER_DEBUG=layer \
            "${launcher[@]}" "$bin" --shared-session-bus --fullscreen "${args[@]}" >"$log" 2>&1 &
        child=$!
        wait_for_socket "$child" "$log"
        printf 'export WAYLAND_DISPLAY=%s\n' "$WAYLAND_DISPLAY" >"$tmp/app.env"
        if [[ $keyboard_test == --indicator ]]; then
            GTK_A11Y=none GDK_BACKEND=wayland GSK_RENDERER=cairo PATH="$fixture:$PATH" timeout 12s python3 -B tools/profiling/verify_indicator.py "$config" "$mode" "$units"
        elif [[ $keyboard_test == --switcher-lock ]]; then
            GTK_A11Y=none GDK_BACKEND=wayland GSK_RENDERER=cairo PATH="$fixture:$PATH" timeout 18s python3 -B \
                tools/profiling/verify_switcher_lock.py "$config" "$mode" "$units"
        fi
        if [[ -n $node && $pixels == yes ]]; then
            if ! python3 -B tools/profiling/verify_fullscreen_presenter.py "$client" "$node" "$tmp/capture.sh" "$mode" "$config/frames.csv"; then
                tail -n 30 "$log" >&2
                exit 1
            fi
            if [[ $mode == sampled ]] && ! grep -q 'Vulkan sampled fullscreen client without GLES composition' "$log"; then
                echo 'Fullscreen pixels matched but Vulkan client sampling was not exercised.' >&2
                exit 1
            fi
        fi
        if [[ -n $node && ( $pixels == lock || $mode == sampled || ${STRATA_TEST_PRIME_VIEW:-0} == 1 || ${STRATA_TEST_OPACITY:-0} == 1 ) ]] &&
            ! python3 -B tools/profiling/verify_fullscreen_churn.py \
            "$client" "$node" "$tmp/capture.sh" "$config/frames.csv" "$child" --units "$units" --presenter "$mode" "${churn_args[@]}"; then
            tail -n 30 "$log" >&2
            exit 1
        fi
        if [[ $pixels == cursors ]]; then
            if ! env -u WAYLAND_DEBUG python3 -B tools/profiling/verify_nested_cursor.py "$client" "$log" "$mode" "$units"; then
                tail -n 8 "$tmp/weston.log" >&2
                exit 1
            fi
        elif [[ $pixels == yes ]]; then
            for suite in precommit-child stack; do
                if ! timeout 90s python3 -B tools/profiling/verify-idle-tree.py "--$suite" \
                    --app-env "$tmp/app.env" --client "$client" --output "$tmp/$mode/$suite" \
                    --capture bash "$tmp/capture.sh"; then
                    tail -n 30 "$log" >&2
                    exit 1
                fi
            done
        fi
        if ! kill -0 "$child" 2>/dev/null || grep -Eq 'Validation Error|VUID-|SYNC-HAZARD-|panicked' "$log"; then
            cat "$log" >&2
            exit 1
        fi
        if [[ $mode != gles ]]; then
            if ! grep -q 'Inserted device layer "VK_LAYER_KHRONOS_validation"' "$log" ||
                ! grep -q "GLES composition via $mode" "$log" ||
                ! grep -Eq '^Nested Vulkan WSI: (MAILBOX|FIFO), confirmed lock transitions$' "$log"; then
                echo "$mode presenter or validation missing" >&2
                exit 1
            fi
            if [[ $pixels == yes ]]; then
                python3 -B tools/profiling/compare_presenters.py "$tmp/gles" "$tmp/$mode"
            fi
        fi
        kill "$child"
        wait "$child" 2>/dev/null || :
        child=
    done
    exit 0
fi
# This bus is private to dbus-run-session. Exercise both clients against
# Strata itself, not the user's compositor or a physical display.
"$bin" --shared-session-bus --quick-settings >"$tmp/host.log" 2>&1 &
strata=$!
wait_for_socket "$strata" "$tmp/host.log"
check --nested --composition
if [[ $bridge == yes ]]; then
    check --bridge
    check --sampled-bridge
fi
if [[ -n $client ]]; then
    timeout 20s "$client" --shm
    timeout 20s "$client" --render-node "$node"
    if [[ $bridge == yes ]]; then
        # A live Strata child now presents its desktop through sampled quads to
        # the outer Strata host. Exercise real clients on that child's socket.
        VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation VK_LAYER_VALIDATE_SYNC=1 \
            VK_LOADER_DEBUG=layer "$bin" --shared-session-bus --vulkan-sampled-present \
            --quick-settings >"$tmp/sampled.log" 2>&1 &
        child=$!
        wait_for_socket "$child" "$tmp/sampled.log"
        timeout 20s "$client" --shm
        timeout 20s "$client" --render-node "$node"
        if ! kill -0 "$child" 2>/dev/null ||
            ! grep -q 'Inserted device layer "VK_LAYER_KHRONOS_validation"' "$tmp/sampled.log" ||
            ! grep -q 'GLES composition via sampled quads' "$tmp/sampled.log" ||
            grep -Eq 'Validation Error|VUID-|SYNC-HAZARD-|panicked' "$tmp/sampled.log"; then
            cat "$tmp/sampled.log" >&2
            echo 'Live sampled presentation failed or validation was not inserted.' >&2
            exit 1
        fi
        echo 'Verified SHM and timeline clients on live sampled presentation.'
    fi
fi
SESSION
