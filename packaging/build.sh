#!/usr/bin/env bash
# Run only in a disposable build container. Install the resulting package there.
set -euo pipefail
version=$(awk -F '"' '/^version = / {print $2; exit}' Cargo.toml)
if [[ ${GITHUB_REF_TYPE:-} == tag ]]; then
    tag=${GITHUB_REF_NAME#v}
    if [[ ${tag%%-*} != "$version" || ! $GITHUB_REF_NAME =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[1-9][0-9]*)?$ ]]; then
        echo "Expected v$version or a numbered alpha, beta or rc tag for that version" >&2
        exit 1
    fi
    version=${tag/-/\~}
else
    version="$version~0.git.${GITHUB_RUN_NUMBER:-0}"
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root="$work/root"
mkdir -p dist "$root/usr/share/strata-shell"
install -Dm755 -t "$root/usr/bin" target/release/strata-shell target/release/strata-settings
install -Dm644 -t "$root/usr/share/applications" data/io.strata.Shell.Settings.desktop
cp -a data/share/. "$root/usr/share/strata-shell/"
cp -a data/xdg-desktop-portal "$root/usr/share/"
docs="$root/usr/share/doc/strata-shell"
install -Dm644 -t "$docs" LICENSE THIRD_PARTY.md README.md
cp -a licenses "$docs/"
install -Dm644 -t "$docs/assets" assets/*-LICENSE assets/*-LICENCE

case "${1:-}" in
    rpm)
        rpmbuild -bb --define "_topdir $work/rpm" --define "payload $root" \
            --define "strata_version $version" packaging/strata-shell.spec
        cp "$work"/rpm/RPMS/x86_64/strata-shell-*.rpm dist/
        dnf install -y ./dist/*.rpm
        ;;
    deb)
        mkdir -p "$work/debian" "$root/DEBIAN"
        cat >"$work/debian/control" <<CONTROL
Source: strata-shell
Section: x11
Priority: optional
Maintainer: Strata Shell contributors <noreply@github.com>

Package: strata-shell
Architecture: any
Description: Strata Wayland compositor and Settings
CONTROL
        deps=$(cd "$work" && dpkg-shlibdeps -O root/usr/bin/strata-{shell,settings})
        cat >"$root/DEBIAN/control" <<CONTROL
Package: strata-shell
Version: $version-1
Architecture: amd64
Maintainer: Strata Shell contributors <noreply@github.com>
Depends: ${deps#shlibs:Depends=}, dbus-daemon, libegl1, libgles2, libvulkan1
Description: Strata Wayland compositor and Settings
CONTROL
        dpkg-deb --root-owner-group --build "$root" dist/
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends ./dist/*.deb
        ;;
    *) echo "Usage: $0 rpm|deb" >&2; exit 2 ;;
esac
test -f /usr/share/strata-shell/icons/Yaru/index.theme
test -f /usr/share/applications/io.strata.Shell.Settings.desktop
for binary in /usr/bin/strata-{shell,settings}; do
    test -x "$binary"
    linked=$(ldd "$binary")
    echo "$linked"
    [[ "$linked" != *"not found"* ]]
done
