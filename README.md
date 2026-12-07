# Strata Shell

Strata is a Wayland stacking compositor written in Rust with Smithay. Its desktop follows GNOME Shell 51, with Yaru icons, Ubuntu Sans, and an OLED-black shell theme. Try it nested inside a Linux Wayland session. The native DRM/KMS backend is experimental.

![Strata’s Activities overview with a live preview of the Settings window, workspace indicators, and dash](docs/screenshots/overview.png)

## Features

- Search installed apps from Activities, switch between live window previews, and arrange windows with editable tiling layouts.
- Open Quick Settings for system controls, power actions, and notification history. Click the clock for the calendar, weather, and world clocks.
- Set background blur per shell component, from a frosted panel to a refractive Liquid Glass popover.
- Customize shortcuts, titlebar buttons, accent colors, and display scaling in Strata Settings, built with GTK4, libadwaita, and Relm4.

![Strata’s OLED Quick Settings panel beside the Appearance page, with Night Light, Dark Style, and Background Blur controls](docs/screenshots/quick-settings.png)

## Quick start

From a Linux Wayland desktop with stable Rust and the [build dependencies](docs/RUNNING.md#build-dependencies) installed, build both binaries and launch Settings inside Strata.

```sh
cargo build --locked --release --features settings-app --bins
./target/release/strata-shell --command "$PWD/target/release/strata-settings"
```

Click **Activities** or press **Super** to open the overview. Close the host window to end the nested session.

## Documentation

- [Build, run, and configure displays](docs/RUNNING.md) · [Desktop controls and settings](docs/DESKTOP-GUIDE.md)
- [GNOME parity](docs/PARITY.md) · [Native extension ports](docs/NATIVE-PORTS.md)
- [Shell toolkit](docs/SHELL-TOOLKIT.md) · [GLES rendering](docs/RENDERING.md) · [Profiling](tools/profiling/README.md)
- [Planned Vulkan 1.3 backend](docs/VULKAN-ROADMAP.md) · [Optional Vulkan 1.4 features](docs/VULKAN-1.4.md)

## License

Strata Shell is licensed under [GPL-3.0-only](LICENSE). Bundled fonts, icons, and upstream code have their own [attributions and licenses](THIRD_PARTY.md).
