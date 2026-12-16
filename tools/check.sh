#!/bin/sh
set -eu

cd "$(dirname "$0")/.."

cargo check --locked --features settings-app --bin strata-shell --bin strata-settings || {
    status=$?
    printf '\nIf a native dependency is missing, see docs/RUNNING.md#build-dependencies.\n' >&2
    exit "$status"
}
