# Strata and GNOME Shell 51 on a virtual display

This comparison measures the resources needed to keep a desktop visible and to serve the same Wayland client. It uses one Linux machine, one copy of Mesa, and a 1280 × 720 virtual output at 60 Hz and 100% scale. The test machine has no DRM device. Pixel processing runs on the CPU, so the results apply to this software-rendered configuration. Physical GPU performance, battery life, direct scanout, and input-to-display latency require a hardware comparison.

[All measurements and ranges](results.md) · [Per-trial data](trials.csv) · [Individual frame callbacks, compressed CSV](callbacks.csv.gz)

## What runs on each side

| Component | Configuration |
| --- | --- |
| Strata | Revision `6d1aaf4`, built with `cargo build --locked --release --bin strata-shell` using rustc 1.100.1. Bundled Yaru assets and default shell effects. |
| GNOME | Debian GNOME Shell `51.0-4+b1` and Mutter `51.0-3`, standard GNOME session mode, stock theme, no user extensions. |
| Rendering | Mesa `26.2.8-2`, LLVM `22.1.8-4`, llvmpipe, three llvmpipe workers. Both binaries load the same userspace driver from the same Debian sid filesystem. |
| Host | Intel Xeon Platinum 8573C, x86-64 Linux 6.18.64. Five logical CPUs visible, four CPUs of cgroup quota, 16 GiB memory limit. |
| Strata presentation | A fullscreen nested Strata instance on its own Weston 16.0.2 headless output with the Pixman renderer. |
| GNOME presentation | Mutter’s headless surfaceless renderer and its own virtual monitor. GNOME needs no separate parent compositor on this route. |
| Services | Each trial has a fresh home, runtime directory, and private session bus. Both shells use a minimal test system without desktop hardware, a display manager, or the full GNOME service session. |

**The charts account for the different presentation routes.** For Strata they sum the shell and its dedicated Weston process. For GNOME they use the combined GNOME Shell/Mutter process. The results table also gives shell-only memory and rendering CPU. The SHM client, benchmark driver, D-Bus processes, and session helpers are outside these totals. Summed proportional set size (PSS) apportions shared resident pages across processes. These figures describe the display processes and their resources, rather than the memory required to boot a complete distribution.

## Workloads

- **Desktop and overview.** Read PSS from `/proc/PID/smaps_rollup` and measure process CPU time across a five-second idle interval after settling. Repeat with one mapped 320 × 180 SHM client that has received a frame callback and stops committing. Measure the empty Activities overview in a separate fresh process for each shell.
- **Sparse damage.** Map a fullscreen 1280 × 720 XRGB8888 SHM client. On each update it allocates a fresh buffer and changes one 60 × 60 patch. The document-scroll case repaints the central viewport at a four-pixel scroll step. The full-repaint case reports damage across the entire buffer.
- **Callback only.** After mapping the same fullscreen surface, request another frame callback and commit without attaching a new buffer or damaging pixels. This exercises each compositor’s pacing policy.
- **Timing.** After 12 warm-up updates, send 120 updates, one outstanding at a time. Record the client’s monotonic timestamps immediately after queuing each surface commit and on receiving its callback. Compute p95 within each trial, then take the median of the eight run-level p95s. Callback timing reflects when the compositor permits another update. A physical monitor can present the pixels at a different time.
- **CPU.** Read each process’s Linux CPU clock, including all its threads. Idle CPU is a percentage of one logical core. Under client load, divide CPU time by acknowledged updates. A slower compositor cannot earn a lower per-update cost simply by serving fewer frames in a second. The detailed table includes achieved update rate.

## Repetition and interpretation

The runner first warms both shells and discards that pair. It then runs eight pairs, restarting the shells and alternating which goes first. Within a pair, both shells use the same client workload order. Across pairs, the runner rotates the four client workloads so each occupies each position twice. Disk caches stay warm. Both desktops advertise a current 1280 × 720 mode at 60 Hz. The client checks the configured surface size, requires sequential acknowledgements, and records every queued commit and callback. A failure aborts the run. An interruption during pair eight required restarting that pair. Both shells repeated it in the scheduled order with the same warm cache, and the published data uses only the completed repeat.

Dots in the charts give run medians. Lines give the observed minimum and maximum across independent sessions. Pair counts in the table show how often the ordering repeats. The README highlights an advantage or disadvantage when all eight pairs agree and the median relative difference is at least 5%. Smaller effects and mixed orderings remain in the results table. Eight repeats characterize this machine and workload. Other drivers, display routes, shell versions, extensions, resolutions, and clients can change the ordering.

## Reproduce

Use Linux with Python 3, a C compiler, the Wayland client development files, wayland-protocols, wayland-utils, Weston with its headless backend and kiosk shell, D-Bus, GNOME Shell 51, and Mesa llvmpipe. The runner needs working GSettings schemas, fonts, MIME and icon caches, and a system bus. Use the same software versions and a quiet host for directly comparable numbers. Start in a Strata source checkout.

```sh
cargo build --locked --release --bin strata-shell
build=$(mktemp -d)
xml="$(pkg-config --variable=pkgdatadir wayland-protocols)/stable/xdg-shell/xdg-shell.xml"
wayland-scanner client-header "$xml" "$build/xdg-shell.h"
wayland-scanner private-code "$xml" "$build/xdg-shell.c"
cc -O2 -I"$build" tools/profiling/damage-client.c "$build/xdg-shell.c" \
  $(pkg-config --cflags --libs wayland-client) -o "$build/damage-client"

python3 tools/profiling/shell-comparison/measure.py /tmp/strata-gnome-results \
  --strata "$PWD/target/release/strata-shell" --client "$build/damage-client" \
  --pairs 8 --frames 120 --settle 5 --idle 5
python3 tools/profiling/shell-comparison/report.py /tmp/strata-gnome-results
```

Use a fresh, short output path so Unix socket names fit. The report script requires Matplotlib. It checks that each pair contains every workload on both shells and that the published p95s match the individual frame traces. To regenerate the published tables and charts, run it against this document’s directory.

[Measurement runner](../../../tools/profiling/shell-comparison/measure.py) · [Report generator](../../../tools/profiling/shell-comparison/report.py) · [Wayland workload](../../../tools/profiling/damage-client.c)

The published run used the Debian sid amd64 packages available on December 7, 2026, including `fonts-adwaita-sans 51.0+dfsg-1`. The test environment could decode the stock GNOME wallpaper and a symbolic Adwaita icon. It lacked active GDM, NetworkManager, AccountsService, and an Evolution calendar backend. The test exercises compositor behavior with that service set. Neither side runs other applications during the idle desktop or overview interval.
