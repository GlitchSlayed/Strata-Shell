# Strata Shell contributor guide

Strata is a Rust 2024 Wayland stacking compositor built on the local Smithay fork. It runs nested under a Linux Wayland compositor or directly on DRM/KMS. GLES is the current renderer. See the [Vulkan 1.3 roadmap](docs/VULKAN-ROADMAP.md) and [RFC](rfcs/STRATA_VULKAN_RFC.md) for planned work.

## Where to work

- `src/main.rs` starts the compositor. `src/state.rs`, `src/handlers/`, `src/input.rs`, and `src/grabs/` handle compositor state, Wayland protocol events, and input.
- `src/shell.rs`, `src/shell_ui/`, `src/shell_components.rs`, and feature modules such as `src/quick_settings/` own the compositor UI. Start with [Shell toolkit](docs/SHELL-TOOLKIT.md) for retained layout, transitions, and accessibility.
- `src/settings.rs` and `src/settings_window.rs` are entry points for the separate GTK4/libadwaita/Relm4 Settings app, enabled by `settings-app`. Put models needed by both binaries in the shared library rooted at `src/lib.rs`. This includes the settings schema in `src/config.rs` and display preferences in `src/native_display/`.
- `src/output_session.rs`, `src/render_thread.rs`, `src/presentation.rs`, and `src/kms/native/` cover output scheduling and presentation. Follow client commits through `src/client_scene.rs`, `src/client_sync.rs`, and `src/frame_callbacks.rs`. Read [Rendering stack](docs/RENDERING.md) before changing these paths.
- `assets/` and `data/` hold bundled assets and desktop integration files. `examples/` and `tools/profiling/` hold test clients, replay fixtures, and analysis tools. Use the [profiling guide](tools/profiling/README.md) to find the existing fixture for a change. Treat `vendor/smithay/` as a local fork and keep changes there scoped to the backend or protocol behavior that requires them. See its [contribution guide](vendor/smithay/CONTRIBUTING.md) for upstream work.

## Implementation invariants

- Treat systemd as a runtime dependency of the native desktop. Prefer documented
  logind and systemd user-manager interfaces to custom daemons or subprocess
  supervisors. Keep session units scoped to the session that owns them; nested
  runs must not start, stop, or change the host's graphical session. Preserve
  logind and Polkit authorization for privileged requests.
- Keep Wayland dispatch, input, and shell models on the dispatch thread. Publish immutable scene snapshots to the render worker, which owns the presentation GLES context and animation clock. Preserve buffer ownership through acquire readiness, GPU reads, and, for scanout, the replacing flip or confirmed retirement. Acknowledge frame callbacks only through the completed snapshot's eligible boundary.
- Keep logical geometry and device pixels distinct. Reuse retained layout for drawing, hit testing, blur and transitions. When changing controls, update their semantic bounds, stable IDs and accessible names along with the visible layout.
- Preserve idle behavior and damage tracking. Paint changes should invalidate the affected regions, including old bounds when content moves or disappears. Preserve full repair when buffer history is unavailable. For scheduling changes, check that independent outputs keep their own cadence and mirrored connectors finish before a shared buffer is reused.
- Use the shared config parser and save paths. Preserve defaults for missing fields, legacy Aurora profile migration, atomic updates, and last-known-good behavior on invalid reloads. Settings edits should merge against their baseline through `Config::save_changes` so they preserve unrelated live edits. Use temporary XDG directories for smoke tests that write settings or session data.

## Commit and push

During early solo development, commit verified changes and push them directly to `origin/main`. Start from the latest upstream `main` and preserve any unrelated work.

## Build and verify

Use stable Rust on Linux. [Building and running Strata](docs/RUNNING.md) lists native dependencies, including the GTK4 and libadwaita 1.4+ development packages for Settings. Run [`./tools/check.sh`](tools/check.sh) from the repository root to check both binaries after shared library changes. For changes limited to one binary, use its focused check.

```sh
cargo +stable check --locked --bin strata-shell
cargo +stable check --locked --features settings-app --bin strata-settings
```

[CI](.github/workflows/ci.yml) uses these commands for full builds and tests:

```sh
cargo +stable build --locked --release --features settings-app --bins --examples
dbus-run-session -- cargo +stable test --locked --release --features settings-app --lib --bins
/usr/bin/python3 -B -m unittest discover -s tools/profiling -v
```

For focused Rust tests, select `--lib`, `--bin strata-shell`, or `--features settings-app --bin strata-settings` and pass a test filter. Use `--profile preview` for optimized iterative builds in `target/preview`. The profiler suite's native dependencies are listed in its CI job.

For a UI smoke test, use an existing Linux Wayland session and launch Settings inside the nested compositor:

```sh
cargo build --locked --profile preview --features settings-app --bins
./target/preview/strata-shell --command "$PWD/target/preview/strata-settings"
```

Confirm that Settings opens inside the nested window and that opening Activities through the panel or Super shows the overview. Use the gallery and semantic inspector in the profiling guide for shell UI changes. For rendering changes, select the relevant pixel, damage, or cadence fixture. CI exercises the ignored framebuffer-clear regression with surfaceless Mesa GLES 2 and 3. For native modes, scanout, hotplug, and multi-output behavior, use a dedicated VKMS guest or test DRM card and follow the profiling guide's prerequisites. Report which backends and fixtures were actually exercised.
