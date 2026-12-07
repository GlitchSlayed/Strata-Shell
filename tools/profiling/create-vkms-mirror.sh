#!/bin/sh
# Create a disposable configfs VKMS card. Each connector gets its own CRTC.
set -eu

if [ "$#" -ne 2 ]; then
    echo "Usage: $0 CARD_NAME both-overlays|first-overlay" >&2
    exit 2
fi
case "$1" in ''|.|..|*[!a-zA-Z0-9_-]*) echo "Invalid configfs card name" >&2; exit 2 ;; esac
case "$2" in both-overlays|first-overlay) ;; *) echo "Unknown overlay layout: $2" >&2; exit 2 ;; esac

card=/sys/kernel/config/vkms/$1
mkdir "$card"
cleanup() {
    for i in 0 1; do
        rm -f "$card/connectors/d$i/possible_encoders/e$i" "$card/encoders/e$i/possible_crtcs/c$i" \
              "$card/planes/o$i/possible_crtcs/c$i" "$card/planes/p$i/possible_crtcs/c$i"
        for entry in "connectors/d$i" "encoders/e$i" "planes/o$i" "planes/p$i" "crtcs/c$i"; do
            if [ -d "$card/$entry" ]; then rmdir "$card/$entry"; fi
        done
    done
    rmdir "$card"
}
trap cleanup EXIT
for i in 0 1; do
    mkdir "$card/crtcs/c$i" "$card/planes/p$i" "$card/encoders/e$i" "$card/connectors/d$i"
    echo 1 > "$card/planes/p$i/type"
    echo 1 > "$card/connectors/d$i/status"
    ln -s "$card/crtcs/c$i" "$card/planes/p$i/possible_crtcs/c$i"
    ln -s "$card/crtcs/c$i" "$card/encoders/e$i/possible_crtcs/c$i"
    ln -s "$card/encoders/e$i" "$card/connectors/d$i/possible_encoders/e$i"
    if [ "$i" = 0 ] || [ "$2" = both-overlays ]; then
        mkdir "$card/planes/o$i"
        echo 0 > "$card/planes/o$i/type"
        ln -s "$card/crtcs/c$i" "$card/planes/o$i/possible_crtcs/c$i"
    fi
done
echo 1 > "$card/enabled"
trap - EXIT
