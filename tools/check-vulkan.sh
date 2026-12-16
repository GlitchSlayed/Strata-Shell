#!/bin/sh
# One explicit driver per run. A passing software device must never mask a
# failure on another ICD, and this check does not certify Linux interop.
set -eu
cd "$(dirname "$0")/.."

case "${VK_DRIVER_FILES:-}" in
    ''|*:*) echo "Set VK_DRIVER_FILES to a single Vulkan ICD manifest." >&2; exit 2 ;;
esac
test -r "$VK_DRIVER_FILES" || { echo "Cannot read $VK_DRIVER_FILES" >&2; exit 2; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export XDG_CONFIG_HOME="$tmp/config" XDG_CACHE_HOME="$tmp/cache"
export XDG_STATE_HOME="$tmp/state" XDG_DATA_HOME="$tmp/data" GSETTINGS_BACKEND=memory
mkdir -p "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME" "$XDG_DATA_HOME"
export VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation
export VK_LAYER_ENABLES=VK_VALIDATION_FEATURE_ENABLE_SYNCHRONIZATION_VALIDATION_EXT
export VK_LOADER_DEBUG=layer

check() {
    if ! "$@" >"$tmp/log" 2>&1; then
        cat "$tmp/log" >&2
        exit 1
    fi
    # A misspelled layer or a missing library can otherwise silently pass.
    if ! grep -q 'Inserted device layer "VK_LAYER_KHRONOS_validation"' "$tmp/log" ||
        grep -Eq 'Validation Error|VUID-|SYNC-HAZARD-' "$tmp/log"; then
        cat "$tmp/log" >&2
        echo "Vulkan validation missing or reported errors" >&2
        exit 1
    fi
    grep -v '\[Vulkan Loader\]' "$tmp/log"
}

check cargo run --locked --features vulkan --bin strata-shell -- --check-vulkan --composition
check cargo test --locked --features vulkan --bin strata-shell vulkan -- \
    --include-ignored --nocapture --test-threads=1
