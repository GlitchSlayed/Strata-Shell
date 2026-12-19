# Strata Shell

Strata is a Wayland stacking compositor written in Rust with Smithay. Its desktop follows GNOME Shell 51, with Yaru icons, Ubuntu Sans, and an OLED-black shell theme. Try it nested inside a Linux Wayland session. The native DRM/KMS backend is experimental.

![Strata’s Activities overview with a live preview of the Settings window, workspace indicators, and dash](docs/screenshots/overview.png)

## Features

- Search installed apps from Activities, switch between live window previews, and arrange windows with editable tiling layouts.
- Open Quick Settings for system controls, power actions, and notification history. Click the clock for the calendar, weather, and world clocks.
- Set background blur per shell component, from a frosted panel to a refractive Liquid Glass popover.
- Customize shortcuts, titlebar buttons, accent colors, and display scaling in Strata Settings, built with GTK4, libadwaita, and Relm4.

![Strata’s OLED Quick Settings panel beside the Appearance page, with Night Light, Dark Style, and Background Blur controls](docs/screenshots/quick-settings.png)

## Unapologetically Dependent on systemd

The native Strata desktop will require systemd. It has a reputation for doing too
much, and some of that criticism is fair: its scope is broad, and relying on it
means we won't support systems built around a different init system. That's a
tradeoff we're choosing for Strata, not one every Linux project has to make.

Systemd is already standard on many Linux distributions, including
[Fedora](https://packages.fedoraproject.org/pkgs/systemd/systemd/) and
[Debian](https://www.debian.org/doc/debian-policy/ch-opersys.html). More
importantly, its pieces are designed to work together. Services can start and
stop with the desktop session, logind can coordinate device access and suspend,
and the journal gives us a common place to check when a service fails. We'd
rather build on those interfaces than write our own. That gives us a better
shot at a consistent Linux desktop across distributions without asking them all
to work the same way.

Quick Settings already uses [systemd-logind](https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html)
for authorized system power actions. The broader integration is planned:

- Use logind for native seat and session lifecycle, device access, idle state,
  and suspend inhibitors. Leave lock-screen rendering to the compositor.
- Use the [systemd user manager](https://www.freedesktop.org/software/systemd/man/latest/systemd.special.html)
  for graphical session targets and helper services. Use readiness notifications,
  socket or D-Bus activation, and timer or path units where they fit.
- Use slices and scopes to group processes and apply resource limits where useful.
  Send service diagnostics to the journal so users can inspect them with
  `journalctl`.

This direction does not change the current build requirements or the isolated
nested development workflow.

## Quick start

From a Linux Wayland desktop with stable Rust and the [build dependencies](docs/RUNNING.md#build-dependencies) installed, build both binaries and launch Settings inside Strata.

```sh
cargo build --locked --release --features settings-app --bins
./target/release/strata-shell --command "$PWD/target/release/strata-settings"
```

Click **Activities** or press **Super** to open the overview. Close the host window to end the nested session.

## Benchmarks against GNOME Shell 51

Strata used **27% less display-process memory** on the idle desktop and **23% less** in Activities across eight paired runs. At idle, the median was **172 MiB** for Strata including its Weston host, versus **234 MiB** for GNOME Shell 51.0 with Mutter.

![Median and range of desktop memory and idle CPU for the empty desktop, a static window, and Activities](docs/benchmarks/gnome-51/desktop.png)

GNOME led on scrolling and full repaints in all eight pairs. With a fullscreen client scrolling, Strata acknowledged **39 updates/s** versus **60** for GNOME. For a full repaint, Strata used **58.2 ms of CPU per update** versus **8.7 ms**. Both handled a small 60 × 60 update at about **58 updates/s**.

![CPU per update and 95th-percentile Wayland frame callback time for four fullscreen workloads](docs/benchmarks/gnome-51/client.png)

These are software-rendered results at 1280 × 720 and 60 Hz on Mesa llvmpipe. Strata ran nested on Weston and GNOME used its headless virtual monitor. [Method, raw data, and reproduction steps](docs/benchmarks/gnome-51/README.md) · [All 25 comparisons](docs/benchmarks/gnome-51/results.md)

## Documentation

- [Build, run, and configure displays](docs/RUNNING.md) · [Desktop controls and settings](docs/DESKTOP-GUIDE.md)
- [GNOME parity](docs/PARITY.md) · [Native extension ports](docs/NATIVE-PORTS.md)
- [Shell toolkit](docs/SHELL-TOOLKIT.md) · [GLES rendering](docs/RENDERING.md) · [Profiling](tools/profiling/README.md)
- [Planned Vulkan 1.3 backend](docs/VULKAN-ROADMAP.md) · [Optional Vulkan 1.4 features](docs/VULKAN-1.4.md)

## License

Strata Shell is licensed under [GPL-3.0-only](LICENSE). Bundled fonts, icons, and upstream code have their own [attributions and licenses](THIRD_PARTY.md).
