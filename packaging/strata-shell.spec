Name: strata-shell
Version: %{strata_version}
Release: 1%{?dist}
Summary: Strata Wayland compositor and Settings
License: GPL-3.0-only
URL: https://github.com/GlitchSlayed/Strata-Shell
Requires: dbus-daemon, libglvnd-egl, libglvnd-gles, vulkan-loader
%global debug_package %{nil}

%description
Strata is a stacking Wayland compositor with a GTK Settings application.

%install
mkdir -p %{buildroot}
cp -a %{payload}/. %{buildroot}/

%files
%{_bindir}/strata-shell
%{_bindir}/strata-settings
%{_datadir}/applications/io.strata.Shell.Settings.desktop
%{_datadir}/strata-shell
%{_datadir}/xdg-desktop-portal/portals/strata.portal
%{_datadir}/xdg-desktop-portal/strata-portals.conf
%{_docdir}/strata-shell
