# Profiling Strata on Linux

Build a release compositor with symbols and run the recorder inside a Wayland session. Each invocation writes a new directory. The CPU and heap runs need gperftools. CPU recording also needs a C compiler. Native recording uses the system allocator and kernel accounting.

```sh
CARGO_PROFILE_RELEASE_DEBUG=1 cargo build --release --bin strata-shell
tools/profile-shell.py --mode native --output /tmp/strata-native --seconds 30 -- target/release/strata-shell
tools/profile-shell.py --mode cpu --output /tmp/strata-cpu --seconds 30 -- target/release/strata-shell
tools/profile-shell.py --mode heap --output /tmp/strata-heap --seconds 30 -- target/release/strata-shell
tools/profile-ranks.py target/release/strata-shell /tmp/strata-cpu/cpu.prof cpu
tools/profile-ranks.py target/release/strata-shell /tmp/strata-heap/heap.0003.heap live
tools/profile-ranks.py target/release/strata-shell /tmp/strata-heap/heap.0003.heap allocated
```

Interact with the session manually or pass an executable using `--workload`. Its clock starts when Strata announces its Wayland socket. Shell profiling begins at startup. The recorder samples the shell's RSS, PSS, private pages and process CPU ticks every 200 ms. The thread table records the last observed scheduler runtime per TID. Very short-lived threads can finish between reads. Child applications and the host compositor have separate PIDs.

`process.csv` is line-buffered, so a live reader can follow completed samples. `run.json` initially says `recording`. After cleanup it records `complete`, `failed` or `interrupted`, the requested duration, elapsed wall time including startup and cleanup, sample count and return codes for each child that started. A failed workload ends collection at the next poll. SIGINT and SIGTERM preserve completed samples, last-observed thread counters and all decodable trace summaries. A missing asynchronous GPU result stays unresolved. If the recorder itself receives SIGKILL, its initial status can remain on disk. The process CSV and raw trace files can still be inspected and replayed. Thread totals are published during finalization.

CPU recording reserves SIGPROF, registers native pthreads including renderer workers, and samples thread CPU clocks at 100 Hz. Stack owners form disjoint groups, assigned to the nearest symbol in Strata, then to the leaf symbol or backing module if the stack contains no Strata frame. Unnamed executable mappings have their own group. The report reader supports little-endian 64-bit gperftools recordings and needs GNU readelf and addr2line. Preserve the exact binary with the recording. For a full call graph, use `google-pprof --web BINARY PROFILE` or export stacks with `--collapsed`. Set STRATA_PROFILER_LIB to select a particular gperftools shared library.

Heap recording counts allocator calls from early shell startup, with snapshots at one-third, two-thirds and the end of the workload. The live view reports allocations outstanding at that instant. Allocated space counts all bytes allocated since recording started. Neither measures GPU VRAM. Use the separate native run for process memory and CPU comparisons because tracing every allocation affects both.

## Measuring scheduling during an interaction

Add `--thread-timeline` to a recording to sample Linux scheduler counters alongside process memory and CPU. Use the `worker_tid` recorded in each output’s frame CSV to identify its render thread. Thread names can repeat. To inspect a portion of a recording, use elapsed seconds on the same timeline as `process.csv`.

```sh
tools/profile-shell.py --mode native --frames --thread-timeline --seconds 30 --output /tmp/strata-scheduling -- target/release/strata-shell
tools/profile-shell.py --summarize --output /tmp/strata-scheduling --thread-window 8 16
```

The window report prints the first and last included observations and ranks threads by CPU time. Each thread has its own measured duration. `cpu_ns` is time on a CPU, `runqueue_ns` is runnable time waiting for a CPU, and `timeslices` counts kernel scheduling slices. Runqueue accounting depends on the host kernel. The deltas cover adjacent observations inside the selected interval. A thread seen once has zero measured intervals. Threads that start and exit between samples escape this measurement. The recorder identifies lifetimes by TID and kernel start tick.

Each complete line of `thread-timeline.jsonl` contains one snapshot, including a monotonic timestamp for alignment with external events. Ordinary `--summarize` regenerates the full-run `thread-summary.json`. A window query writes its result to standard output. An interrupted recording can replay all complete snapshots before the interruption.

## Replaying the measured input

The bundled workload starts from the calendar and exercises Quick Settings, the app grid, keyboard selection and dismissal. It uses a test seat in a nested Weston 14 instance. From an existing graphical session with Weston 14 development headers installed:

```sh
repo=$PWD
work=$(mktemp -d)
export XDG_RUNTIME_DIR=$work XDG_CONFIG_HOME=$work/config
mkdir -p "$XDG_CONFIG_HOME/strata-shell"
echo '{"output_scale":1.5,"nested_resolution":[1920,1080],"icon_theme":"Yaru"}' > "$XDG_CONFIG_HOME/strata-shell/settings.json"
cc -shared -fPIC "$repo/tools/profiling/weston-input.c" -o "$work/profile-input.so" $(pkg-config --cflags --libs libweston-14)
(cd "$work" && exec weston --backend=x11 --renderer=pixman --shell=kiosk-shell.so --socket=profile-host --modules="$work/profile-input.so" --width=1920 --height=1080 --idle-time=0 --no-config) &
host=$!
trap 'kill "$host"' EXIT
while [ ! -S "$work/profile-host" ]; do kill -0 "$host" || exit 1; sleep .1; done
WAYLAND_DISPLAY=profile-host LP_NUM_THREADS=4 tools/profile-shell.py --mode native --output "$work/native" --seconds 13 --workload "$repo/tools/profiling/workload.py" -- target/release/strata-shell --calendar --fullscreen --allow-software-rendering
```

The measured run used Xvfb as Weston's parent display, llvmpipe and an isolated session bus. Repeat the same workload with the same host, assets, scale and renderer for each build.

Pass `--frames` to record `frames.csv` and `frame-summary.json`. Each CSV row is one desktop render evaluation. The submitted flag distinguishes completed host submissions from evaluations that found no damage. Rows include the dispatch or autonomous animation origin, scene name, refresh rate in millihertz, time relative to trace startup and stage durations in microseconds. For submitted desktop frames, `damage_pixels` counts the changed area passed to the host and `repair_pixels` counts the area redrawn into its back buffer. Buffer age can make the repair larger than the change. The stages cover scene/damage and blur processing, stage preparation and composition, output drawing including capture or color adjustments, and host submission. The summary groups submitted frames by origin and scene, counts over-budget frames and reports nearest-rank P50/P95/P99 times. At 60 Hz the budget is about 16,667 microseconds. Lock-screen submissions appear under the lock view. Direct and overlay scanout have their own view labels. Optional GLES timer queries measure the rendering command stream. Physical presentation and input latency require separate measurements.

Extended desktops record a frame stream and a GLES query stream per render worker. The first worker writes `frame-summary.json` and `gpu-summary.json`. Worker 1 writes `frame-summary.1.json` and `gpu-summary.1.json` from `frames.csv.1` and `gpu-frames.csv.1`. Frame IDs start over in each stream. KMS reports follow the primary controller ID in each trace filename, for example `kms-summary.crtc-55.json`. A single presentation group uses `kms-summary.json`. Its controller table includes each mirrored head that confirmed the group's page flip.

Each frame group reports output draw and host submission times by repair size in `by_repair`. The `equal` group contains submissions with the same positive pixel count for repair and visible damage. The `expanded` group includes a larger repair, `smaller` a smaller repair, and `empty` a submission with both counts zero. Counts and pixel totals distinguish a rare large repair from persistent extra work. Valid GPU queries contribute output timer percentiles to the corresponding group. The KMS summary applies the same comparison to scanout slots and reports transfer and commit-to-flip times. The retained compositor output and the kernel scanout slot each have their own repair history.

Regenerate the JSON reports after a run, including on a machine without a display or graphics driver. This uses the available CSVs and writes each summary atomically. Older frame traces without repair columns retain their original timing summaries.

The frame, GPU, KMS and component reports read complete CSV rows incrementally. Counters accumulate as the file is read. Exact percentile calculations retain timing samples, and GPU attribution indexes delayed results by frame ID within each worker. Peak memory therefore still grows with the number of timings and queries. An unterminated final row contributes no timing.

```sh
tools/profile-shell.py --summarize --output /tmp/strata-native
```

The thread table includes cumulative CPU runtime, runnable wait time and scheduling slices from Linux schedstat. A kernel without scheduler delay accounting can report zero waiting time. Use separate native runs for performance comparisons because heap tracing and stack sampling introduce overhead.

For the indicator damage replay, start with a fresh private Weston runtime, set the nested output to 1600 × 900 at 125%, and keep the calendar closed. Add the repository fixture directory to the environment inherited by both the shell and recorder. The test seat sends three brightness key presses and waits for each backlight acknowledgement.

```sh
PATH="$PWD/tools/profiling/fixtures:$PATH" WAYLAND_DISPLAY=profile-host LP_NUM_THREADS=4 \
  tools/profile-shell.py --mode native --frames --seconds 8.5 --output "$work/indicator" \
  --workload "$PWD/tools/profiling/indicator-workload.py" \
  -- target/release/strata-shell --fullscreen --allow-software-rendering
```

## Inspecting shell component reuse

Add `--components` to a recorder command. The calendar replay above visits the calendar, Quick Settings and the app grid. The compositor records a row in `components.csv` each time a consumer asks for a retained layout. `component-summary.json` reports the count, total time and median time for builds and reuse by component. Folder and application grids have separate entries.

The nanosecond interval covers property comparison, snapshot creation or reuse, and replacement of the retained value. It ends before writing the row. Collecting the input properties happens before this interval. In adaptive mode the notification height has its own entry, `notification-fit`. Output-specific card layouts appear under `notification-cards`. The trace performs file I/O on the shell thread. Use an untraced run for overall latency comparisons.

## Measuring the GLES command stream

Pass `--gpu` to the recorder to enable both CPU frame timing and four presentation-context timestamps per sampled composited frame. For example, add `--gpu` to the native nested replay command above. The GLES driver must expose `GL_EXT_disjoint_timer_query` and timestamp counter bits. `gpu-summary.json` reports availability, sample coverage and P50/P95/P99 durations by origin and shell view. `frames.csv` and `gpu-frames.csv` share a `frame_id`. Results may arrive in a later evaluation.

The nanosecond intervals cover scene and blur updates, retained composition, and final output drawing up to the swap. Each interval measures elapsed time between two markers in the presentation context's command stream. It can include idle time between issuing commands. For the lock view the stages cover preparing the locker tree and its damage, the black clear and surface draws, then output color and frame completion. Asset-worker execution, host composition and physical presentation need separate measurements. A software GLES driver reports its own timeline.

The recorder uses eight sets of four queries. It checks completion on subsequent evaluations and skips sampling when all sets are busy. A driver clock discontinuity invalidates outstanding measurements. Direct and hardware overlay submissions appear under `scanout_bypass` and contribute no GLES duration. On trace shutdown the recorder flushes pending commands and polls available query results for up to 25 ms. The report distinguishes `pending_at_shutdown` and a lost context from an unresolved row in an interrupted recording. Use a separate CPU-only run to measure the instrumentation cost.

## Comparing compiler optimization levels

Build both variants with the same Rust toolchain, dependency lockfile and debug information. Cargo's package override changes code generation for Strata. The existing release dependency artifacts can be reused. From the repository root on Linux:

```sh
binaries=$(mktemp -d)
for level in 3 2; do
    CARGO_PROFILE_RELEASE_DEBUG=1 cargo build --locked --release --bin strata-shell \
        --config "profile.release.package.strata-shell.opt-level=$level"
    cp target/release/strata-shell "$binaries/strata-o$level"
done
```

To measure the edit/build cycle, warm each configuration, touch `src/main.rs` and time the same build again. Run the two saved binaries through the nested replay above with alternating order and separate output directories. Use native process CPU, submitted frame count and frame-time percentiles together. A shell that submits fewer frames can consume less CPU even when each frame costs more. GNU `size -A` reports the executable's text section independently of debug information.

## Checking shared texture uploads

Run the following on a machine with a surfaceless EGL device. The test transfers a translucent, nonuniform pattern through a second GLES context, waits for the worker notification and reads the texture back on the presentation context. It repeats the readback with context sharing disabled in the transfer function.

```sh
cargo test --profile preview --bin strata-shell \
    image_effect::tests::shared_upload_wakes_consumer_and_matches_local_fallback -- --ignored --exact
```

In a nested session, enable an Image stage on the panel blur pipeline and use the frame recorder with `--frames`. An `asset` row identifies a retained frame evaluated after a worker notification. If a dispatch frame already consumed the result, the renderer skips the redundant wake. Stage durations include composition and submission of the panel and its surroundings.

## Observing nested output modes

Build the Wayland protocol probe, source the application environment printed by Strata and start the probe in that session.

```sh
cc tools/profiling/observe-output.c $(pkg-config --cflags --libs wayland-client) -o /tmp/strata-observe-output
/tmp/strata-observe-output --watch
```

Each row reports the output global, physical dimensions, refresh in millihertz and the current and preferred flags. Resize the nested window or move it between host monitors. Run the probe again without `--watch` to see the modes advertised to a new client.

### Inspecting scale from a GTK4 client

Build the observer with GTK 4.12 or newer and run it inside the Strata app environment. Its maximized window prints CSV rows when the GDK surface’s logical size, fractional scale or integer scale factor changes. A fixed 96 × 72 logical rectangle provides a pixel reference. Change Display scale in Strata Settings and return to automatic while keeping the observer mapped.

```sh
cc -O2 tools/profiling/observe-gtk-scale.c $(pkg-config --cflags --libs gtk4) -o /tmp/strata-gtk-scale
GDK_BACKEND=wayland /tmp/strata-gtk-scale
```

### Measuring surface preference overhead

Use Wayland client headers that include compositor version 6. Inside the Strata app environment, build the probe and choose a compositor version and a surface count.

```sh
cc -O2 tools/profiling/surface-scale-client.c $(pkg-config --cflags --libs wayland-client) -o /tmp/strata-surface-scale
/tmp/strata-surface-scale 6 8192
```

After `ready`, record the compositor’s PSS and dispatch-thread CPU counters and press Enter. The next line reports the live surface count, number of integer preference events and last observed scale. Record the counters again, then press Enter to release the surfaces. Run each comparison in a fresh session. The probe binds only the core compositor and creates bare surfaces. Version 5 exercises the older protocol path.

## Replaying small client commits

Build the native Wayland SHM fixture with the stable xdg-shell protocol. Run these commands from the repository root:

```sh
build=$(mktemp -d)
xml="$(pkg-config --variable=pkgdatadir wayland-protocols)/stable/xdg-shell/xdg-shell.xml"
wayland-scanner client-header "$xml" "$build/xdg-shell.h"
wayland-scanner private-code "$xml" "$build/xdg-shell.c"
cc -O2 -I"$build" tools/profiling/damage-client.c "$build/xdg-shell.c" \
    $(pkg-config --cflags --libs wayland-client) -o "$build/damage-client"
```

Start a nested session with frame tracing enabled, source the app environment printed by Strata, then run `"$build/damage-client"`. Enter advances the pattern. The two squares change on alternating commits, with a new SHM buffer each time. The fixture reports full damage on a resize and otherwise sends one 60 × 60 buffer-pixel damage rectangle. Enter `q` to quit. For the filtered case, open Quick Settings over the right-hand square with the Gaussian blur pipeline enabled. Compare `damage_pixels`, `repair_pixels` and `compose_us` against a replay at the same output scale.

Run `"$build/damage-client" --panel-halo` maximized under a transparent Gaussian panel with a 22-pixel radius. The first and third Enter presses toggle a square two buffer pixels below the top of the client. The second and fourth toggle another halfway down. Compare the panel against forced full composition at the same scale. The first square should change the blur above it and the distant square should leave the panel unchanged. Check `damage_pixels` separately from `repair_pixels` since an aged image can still need full repair.

Pass `--scroll` to scroll a document by four logical pixels per commit within fixed gutters, or `--scroll-bands` to submit the same visual update in adjoining eight-row rectangles. Both modes create a fresh SHM buffer. The first frame and each resize report the entire buffer. The ordinary cadence profiler accepts these flags through `--client-arg=--scroll-bands`. Compare per-update CPU in separate runs with `--no-frame-trace`.

To verify all sixteen scroll positions and the return to the first, use a private Wayland host and a command that captures its fullscreen nested output as a cursor-free PNG. The checker starts Strata twice at each scale, once with whole-output redraws and once with the normal damage path. It checks document colors against the client pattern and compares every pixel of the maximized client's captured area.

```sh
python3 tools/profiling/verify-scroll-damage.py --shell target/preview/strata-shell \
    --client "$build/damage-client" --output scroll-check --scales 1 1.25 \
    --capture /path/to/capture-private-output
```

Pass `--paired --spaced-strips` to the damage client to toggle four narrow bands in each of two separated regions. With the cadence profiler, use `--mode damage --paired --client-arg=--spaced-strips`. At 100% scale the client changes 2,400 pixels per commit. Use `--paired` alone to run the two solid square control.

The frame CSV records `stage_clips` and `stage_pixels` for the retained desktop composition pass. The first counts the areas replayed through the layer stack and the second sums their physical area. A full stage redraw records one clip. Reusing the stage without painting records zero. The output can still present a different area due to zoom or buffer age. Summaries sum the stage counters for submitted frames. The summary also lists frames, clips and pixels repainted without a submission under `stage_without_submission`. Older traces omit these optional columns.

Use `--paired` to toggle both squares on the same surface commit with two separate damage rectangles. Use `--paired-popup` to put both patches on the right side underneath the full-size Quick Settings popup at 1920 × 1080 and 150% scale. Record the initial frame, both squares visible, both cleared and the final frame. Compare the full output against the reference, masking only the ticking panel clock. Measure steady-state frame costs separately from startup.

Add `--wait-frame` to make each printed paint acknowledgement wait for the compositor’s Wayland frame callback. A replay can wait for the final acknowledgement before capturing the host window. The callback signals readiness for another frame and does not provide a physical presentation timestamp.

For a covered-window workload, use `--initial-frame` to wait for the first frame callback while the client is visible. Subsequent acknowledgements use protocol round trips so the driver can issue updates while the compositor withholds frame callbacks. Use a separate output capture to verify when the cover appears and what changes on reveal.

For a fixed 40-commit burst in an already settled nested session, feed the same sequence to both builds:

```sh
{ sleep 2; for i in $(seq 40); do echo; sleep 0.105; done; sleep 1; echo q; } |
    "$build/damage-client" --paired
```

Run `python3 tools/profiling/test_gpu_summary.py` for the report join and fallback tests. Run `cargo test --bin strata-shell gpu_trace::tests` for query-pool and timestamp validation.

To exercise output color correction with the paired client, set `night_light` to `{"enabled":true,"scheduled":false,"kelvin":3000}` in the test session’s Strata settings. Use the same Quick Settings blur profile and output scale in both runs. For a change of color state, adjust Night Light temperature in Displays or invoke the “Adjust brightness on the current monitor (down)” shortcut. The first submitted frame at the new level should damage the whole output. Subsequent client commits can use sparse damage again. A native screenshot captures the original client colors. Capturing the host window shows the display correction.

The EGL regression test renders into swapchains of one through five offscreen buffers and compares every pixel against a full redraw as brightness, white point and client patches change:

```sh
cargo test --profile preview --bin strata-shell \
    output_color::tests::recycled_color_buffers_match_full_redraw_during_level_changes -- --ignored --exact
```

For a magnifier replay, use the paired client with a stationary pointer and press Super+Alt+= once to zoom to approximately 1.414×. A client commit that intersects the viewport damages its projected pixels plus the linear-filter footprint. To test an invisible update, use the alternating client at 2×, park the pointer on the left and change the right-hand patch. Its commit should produce a trace evaluation with composition work and zero host damage. Pan to the right to see the updated patch. A pan or zoom change submits a full frame.

The EGL test `magnifier::tests::sparse_magnification_restores_recycled_buffers_across_pans` compares every output pixel with a full redraw across fractional zoom levels, pans and up to five buffers. Run it with `cargo test --profile preview --bin strata-shell magnifier::tests::sparse_magnification_restores_recycled_buffers_across_pans -- --ignored --exact`.

## Measuring client frame cadence

Build the SHM fixture above. From a running Wayland desktop, run a fresh nested Strata session for each workload. Use a new output directory for every run.

```sh
tools/profiling/profile-client-cadence.py --shell target/preview/strata-shell \
    --client "$build/damage-client" --mode static --output /tmp/strata-callbacks
tools/profiling/profile-client-cadence.py --shell target/preview/strata-shell \
    --client "$build/damage-client" --mode damage --output /tmp/strata-damage-callbacks
```

Pass `--base-config FILE` to exercise a particular shell configuration, including image paths in blur pipelines. The profiler copies those settings into its private session, then applies the requested scale, disables setup hints and weather animation, and applies any view-specific settings. The effective configuration is saved as `settings.json` alongside the measurements. Use absolute paths for external assets.

For equal-work comparisons, pass `--rounds N` to `profile-client-cadence.py` in static, damage or burst mode. Each sample warms the client first, then waits for N complete request rounds. Supply `--seconds` for time-based runs and quiet intervals. The following invocation measures three samples with 72 child callbacks per round in a private nested session. Build the overlap client with the XDG bindings used for the damage client.

```sh
python3 tools/profiling/profile-client-cadence.py --shell target/preview/strata-shell \
    --client "$build/overlap-client" --client-arg=--opaque --client-arg=--child-callbacks \
    --mode static --rounds 24 --samples 3 --output child-rounds
python3 tools/profiling/report-client-cadence.py child-rounds
```

The overlap client acknowledges a round after all 72 children receive their callback and supplies the actual delivery count to the profiler. The report can show both CPU per transaction and render-thread CPU per delivered callback. Older overlap-client binaries only report the completed round. With a burst client and event tracing, individual callback timestamps are also available. A three-round sample with seven requests per burst records three completed rounds and 21 callback deliveries.

Use `--mode idle` for a client that has stopped submitting. After four warm-up paints it waits for the measurement interval, records compositor CPU and memory, then times the acknowledgement for one new damaged commit. The interval excludes that last paint. `threads` reports CPU nanoseconds and scheduler slices grouped by Linux thread name, with a separate dispatch entry. A worker's slice count measures times actually scheduled. The host and client have separate processes.

The static client attaches one opaque SHM buffer. Every later commit requests a frame callback on the same content. The damage client alternates changed squares. After four warm-up callbacks, the recorder times each response, reads compositor thread runtimes from Linux schedstat, and records the process PSS and peak RSS in KiB. With frame tracing enabled it also counts render evaluations and submissions. Use `--no-frame-trace` to measure CPU at the current host rate without frame CSV output. Use `--allow-software-rendering` on a software test seat.

For deterministic mode changes, build the refresh module and include it in the private host Weston's `--modules` argument when setting up the seat above.

```sh
cc -shared -fPIC tools/profiling/weston-refresh.c -o "$work/profile-refresh.so" \
    $(pkg-config --cflags --libs libweston-14)
WAYLAND_DISPLAY=profile-host tools/profiling/profile-client-cadence.py \
    --shell target/preview/strata-shell --client "$build/damage-client" \
    --output /tmp/strata-mode-sequence --rate-fifo "$work/refresh.pipe" \
    --rates 30000 144000 59940 0 120000
```

The module sends output mode announcements in millihertz. Zero exercises the unknown-rate case. Weston continues presenting at its configured refresh rate. Keep capture or scanout timestamps separate from callback receipt times.

To check occluded clients, start a private Strata session with the Weston input module, disable blur and bind `switch-windows` to `<Alt>F8`. Source Strata's exported app environment and run the verifier on an otherwise empty desktop.

```sh
tools/profiling/verify-callback-visibility.py --client "$build/damage-client" \
    --input-fifo "$work/input.pipe"
```

The verifier maps two maximized windows, opens and dismisses the switcher, removes the front window and maps a small floating window. It checks that the covered client stops receiving callbacks and that visible clients and thumbnails keep receiving them.

### Checking subsurface and popup role destruction

Build the real Wayland client, start a fullscreen nested Strata at 100% scale, and run the verifier from the host session. Supply the app environment file printed by Strata. The capture command writes a screenshot to standard output. The example uses a host with the screencopy protocol and a single output.

```sh
cargo build --profile preview --example client-buffer-sync
tools/profiling/verify-idle-tree.py --app-env "$app_env" \
    --client target/preview/examples/client-buffer-sync --output /tmp/strata-idle-tree \
    --capture grim -
```

The test samples a mapped parent, a synchronized child, a moved child and an xdg popup. It destroys the child and popup roles in separate steps, keeping each wl_surface alive and issuing no follow-up parent commit. It checks the expected bounds and saves the actual images. To step through the same test manually, launch the example with `--tree` inside Strata and press Enter at each checkpoint.

Pass `--precommit-child` to the verifier to commit the green child buffer and request a frame callback before assigning its subsurface role. The extra checkpoint shows the unchanged parent. The verifier then checks that the existing buffer appears with its expected bounds after parenting, moves, and disappears when the role is destroyed. The client checks that its frame callback arrives after parenting. Use `--precommit-tree` for the corresponding interactive example.

Pass `--stack` to run the same verifier against overlapping siblings. It checks every pixel of the 480 × 320 window against the known SHM colors at fourteen checkpoints, including a disjoint swap, a surface placed behind its parent and two simultaneous corner repaints. The capture must show the whole undecorated window at 100% scale with the pointer outside it.

## Measuring blur through a live scale change

From a Wayland session, launch the nested shell with the calendar open and alternate its output scale between 125% and 175%. Each run uses private settings and reports the first submitted calendar frame at the requested scale. Keep the renderer, output resolution and CPU allocation the same for both builds.

```sh
tools/profiling/profile-blur-scale.py --shell target/preview/strata-shell --output /tmp/strata-scale
```

Use `--allow-software-rendering` for an explicit llvmpipe run. Use `--cycles` for additional samples. Pass `--interval-ms 150 400 650 900 350` to rotate the delay before each settings write and sample different phases of a periodic reader. With the default zero interval, the recorder issues the next write immediately after it observes the previous frame. The first row in `samples.json` is startup. Subsequent rows include the matching frame ID, render time, focus, logical dimensions and the time the recorder observed from settings-file replacement through the inspector reply. Each sample records file-write time (`write_us`), time from replacement until the recorder sees the submitted row (`submit_seen_us`), inspector round-trip time (`inspector_us`) and total observed time (`observed_us`). The recorder polls the trace at 25 ms intervals. The `output_scale` column in `frames.csv` comes from the immutable scene evaluated by the render thread. Compare submitted rows by scale and keep cold and warm costs separate. For native KMS, the render row follows the completed page flip. The GLES pixel reference runs with:

```sh
cargo test --profile preview --bin strata-shell gles_matches_two_pass -- --ignored --nocapture
```

## Capturing the shell widget gallery

Start the private Weston test seat from the replay instructions. Run the gallery against its Wayland socket. Each sample launches a fresh nested compositor, waits for a submitted frame from the requested view, and captures the output through Strata’s native screenshot action.

```sh
WAYLAND_DISPLAY=profile-host tools/profiling/shell-gallery.py \
  --shell target/release/strata-shell --output "$work/gallery" \
  --config "$XDG_CONFIG_HOME/strata-shell/settings.json" --allow-software-rendering
```

The generated Markdown gallery contains the panel, full and compact Quick Settings, calendar, overview and app grid. Each PNG has a JSON control tree, frame trace, component trace and shell log alongside it. Images use the nested output’s pixel dimensions. The optional config supplies theme and scale. Each sample uses a temporary copy with F9 bound to full-screen capture and, for the two Quick Settings samples, an explicit density. The shell reads icons and applications installed on the host through its system data paths. Provider availability affects which controls appear.

## Inspecting a running shell

Start the compositor with `--inspect`. From a terminal inside Strata, the CLI derives the socket from `WAYLAND_DISPLAY`. From the host, pass `--socket "$XDG_RUNTIME_DIR/wayland-1-inspect"`, using the name printed by Strata. The shell creates its listener inside the user’s Wayland runtime directory. Opening the socket produces one versioned JSON document. The shell sends a busy reply if the bounded writer queue fills. The CLI retries briefly. A disconnected reader can open another connection.

```sh
tools/profiling/shell_inspect.py --focused
tools/profiling/shell_inspect.py --at 640 16
tools/profiling/shell_inspect.py --json > tree.json
tools/profiling/shell_inspect.py --file "$work/gallery/calendar.json" --overlay "$work/gallery/calendar.png" > calendar-controls.svg
```

Coordinates are output-local logical pixels. Each output carries its origin, logical size and scale. `--at` lists the path to the most specific published allocation under a point. The SVG embeds the screenshot and uses the logical viewport for its rectangles. Hover over a rectangle to see its ID, role and name.

The following replay uses the same private Weston input fixture as the gallery, with a left-to-right locale. It starts its own Strata process and notification service, opens Run with Alt+F2, types and selects command text with Shift+Home, moves the selected calendar date, opens the power menu and records a sample notification. On an output with room for history, it also pins and unpins the message. For the panel, Run dialog, calendar, Quick Settings and power menu, the report includes 50 sequential client round trips, dispatch and writer thread CPU time from Linux schedstat, and frames submitted during the burst.

```sh
tools/profiling/verify-shell-inspector.py --shell target/preview/strata-shell \
  --scale 1.75 --output "$work/inspector" --allow-software-rendering
```

On a 1280 × 720 host at 175%, use `--history hidden` to exercise the clipped layout. Saved gallery JSON reflects a query immediately after capture. A live clock, service update or animation can advance between the image and the query.

## Profiling notification history

To isolate the layout work, run the grouped-history benchmark in an optimized shell test build. It keeps 64 messages across eight sources, two pins, expanded groups and one output. Each of seven trials requests the same adaptive height and clipped card layout 10,000 times on both paths. The order alternates between trials. Both paths check the same result.

```sh
cargo test --locked --profile preview --bin strata-shell \
  island::retained::tests::profile_stable_grouped_history -- --ignored --exact --nocapture
```

For a system replay, use the private nested Weston host described above. In its private Strata config set `compact_enabled` to true and `compact_mode` to `"auto"`. Use the same configuration for every build. The workload connects to the notification service at the private address published by this Strata instance. It posts 64 messages, replaces eight by ID, then closes all 64. Each call waits for its D-Bus reply.

```sh
WAYLAND_DISPLAY=profile-host LP_NUM_THREADS=4 tools/profile-shell.py --mode native \
  --components --frames --seconds 30 --output "$work/notification-profile" \
  --workload "$repo/tools/profiling/notification-workload.py" \
  -- target/preview/strata-shell --quick-settings --fullscreen --allow-software-rendering
```

The workload records its completion times and message counts in `notification-workload.json`. Allow a longer recording interval on slower hosts. Omit `--components` when comparing CPU time, memory and frame costs across builds.

For the desktop workload, launch a quiet nested session with an empty history, a stationary pointer and an unchanged panel clock. It posts ten low-urgency messages, holds a critical banner for 1.5 seconds, then posts another ten messages behind it. The driver waits for a submitted desktop frame after showing, replacing and closing the active notification. It closes its history messages at the end.

```sh
WAYLAND_DISPLAY=profile-host tools/profile-shell.py --mode native --frames \
  --seconds 25 --output "$work/notification-desktop" \
  --workload "$repo/tools/profiling/notification-workload.py" --workload-arg=--desktop \
  -- target/preview/strata-shell --fullscreen --allow-software-rendering
```

Each interval in `notification-desktop.json` records its first zero-based data row in `frames.csv`, render evaluations, frame submissions, damaged pixels and overlay upload bytes. Unrelated visible changes also count. A quiet interval with zero rows means the render worker received no frame to evaluate.

Pass `--workload-arg=--replacements` in place of `--workload-arg=--desktop` to measure a single critical notification through twelve title edits, twelve timeout renewals and twelve alternating one-line and four-line bodies. The driver checks the returned D-Bus ID and waits for a desktop submission on every visible edit. Allow at least 25 seconds on a nested software renderer. Each interval in `notification-replacements.json` records the first frame row, number of evaluations and submissions, damaged and repaired pixels, shell texture upload bytes, elapsed scene preparation in `scene_us` and elapsed render evaluation in `render_us`. Compare the height interval with the same notification blur profile and output scale on both builds. For a chain ending in Liquid Glass, use a preceding Color stage to measure reuse of a stable filtered input. Run a second comparison with a preceding Corner or Wave stage to exercise the geometry-dependent path. Title changes and deadline renewals exercise separate paths.

Pass `--workload-arg=--banner-preview` to compare expanded seven-paragraph and 512-paragraph messages through the private notification service. Both have six visible lines at the standard output size. Each group changes a visible digit twelve times using the same notification ID. `notification-preview.json` records frames, uploads, damage and rendering times per group. To measure text shaping on the Wayland thread, use the CPU or heap profiler alongside this workload. The frame trace starts after dispatch has prepared the shell scene.

Use `--workload-arg=--banner-actions` and append `--run-dialog` to the shell command to exercise a changing overlap. The workload edits one critical notification twelve times, adds a “View log” action, edits it twelve times again, removes the action and repeats the edits. Adding and removing the action each change only the button. At 1280 × 720 and 125% scale with Gaussian blur enabled for dialogs and notifications, the taller banner reaches the dialog. In `notification-actions.json`, the `add_action` interval then reports an initial lower-layer upload. Compare the three steady intervals using `stage_pixels`, `repair_pixels` and `render_us`. Overlap depends on output geometry, text scale and theme.

## Profiling popup transition batches

Run the private Weston seat with Quick Settings in on-demand compact mode. In the isolated Strata configuration set `compact_enabled` and `remember_expanded` to true, `compact_mode` to `"demand"`, and `compact_expanded` to false. Start with an empty notification history. The workload focuses the footer with Shift+Tab, then activates it twelve times, including three reversals after 180 ms. It records each acknowledged state change.

```sh
WAYLAND_DISPLAY=profile-host LP_NUM_THREADS=4 tools/profile-shell.py --mode native \
  --gpu --seconds 12 --output "$work/compact-profile" \
  --workload "$repo/tools/profiling/compact-workload.py" \
  -- target/preview/strata-shell --quick-settings --fullscreen --allow-software-rendering
```

In `frames.csv`, `transition_draws` counts solid-fill and texture draw submissions during a popup transition. `transition_regions` counts the destination rectangles in those calls. Both fields are summed by scene and frame origin in `frame-summary.json`. They exclude the desktop, base overlay and client surfaces. The GLES backend can use instancing or its vertex fallback. Physical driver command counts can differ from the renderer submissions. Earlier frame traces remain readable.

The same workload exercises shared popup texture preparation. In a composed frame, `transition_textured_layers` counts visible texture patches and `transition_source_preparations` counts the snapshots resolved through Smithay’s context-specific texture cache. A popup can sample the old image, the new image or both. A cache hit still counts as one preparation. Each count is independent of the number of scissor passes.

To measure the CPU cost of preparing already-warm textures in isolation, run the following with an EGL device available. Each trial prepares 5,000 frames of 32 patches against two shell buffers. Trial order alternates. Rasterization, uploads to a cold context and driver draw execution fall outside this timing.

```sh
cargo test --locked --profile preview --bin strata-shell \
  transitions::texture::tests::profile_warm_transition_preparation -- --ignored --exact --nocapture
```

For popup damage, group the submitted `animation/quick-settings` frames by whether they drew any transition layers. Divide the sum of `damage_pixels` by the output area times the number of frames in that group. Use `repair_pixels` for the acquired host buffers. Frame cadence can change when partial repaint becomes cheaper, so report the frame count and total damaged pixels as well as the per-frame averages. The following GLES test verifies reversals and the final dismissal frame.

```sh
cargo test --locked --profile preview --bin strata-shell \
  transitions::texture::tests::repainting_previous_and_current_popup_bounds_matches_full_frames \
  -- --ignored --exact
```

## Checking client buffer synchronization

Run the client inside the Wayland session under test. For a nested instance, source the application environment printed by Strata at startup. With an accessible host compositor, the SHM check also runs on llvmpipe.

```sh
cargo build --locked --profile preview --example client-buffer-sync
timeout 20s target/preview/examples/client-buffer-sync --shm
```

The check prints whether the session advertises the DRM timeline protocol, configures a native xdg-toplevel, attaches a shared-memory buffer and waits for its frame callback.

On a settled desktop, run the following probe. It completes 32 server round trips without creating a surface. With frame tracing enabled, compare the submitted frames before and after the probe to check that Wayland dispatch works while the output is idle.

```sh
timeout 3s target/preview/examples/client-buffer-sync --idle
```

For a nested session, prefer a matching **render node**. This allocates a linear XRGB8888 GBM buffer without opening a primary node or changing physical scanout. The client checks a delayed acquire, two commits of the same buffer with distinct release points, and destruction of a surface whose producer never signals.

```sh
cargo build --locked --features vulkan --bin strata-shell --example client-buffer-sync
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.x86_64.json \
  ./tools/check-vulkan-nested.sh --bridge --render-node /dev/dri/renderD128
```

The script runs the actual linux-drm-syncobj-v1 client on a private Strata socket. It checks the existing GLES compositor alongside separate Vulkan diagnostics; it does not imply the Vulkan worker directly consumes those timeline points. In an already isolated session, the standalone command is `target/debug/examples/client-buffer-sync --render-node /dev/dri/renderD128`.

For the legacy hardware check, use the card node belonging to the GLES presentation device. The client opens that node to allocate a linear XRGB8888 dumb buffer and export it as a PRIME DMA-BUF. It requires support for that allocation and format on the tested driver. The client opens a small window and issues no modeset requests.

```sh
timeout 30s target/preview/examples/client-buffer-sync --card /dev/dri/card0
```

The hardware check holds a producer point unsignaled, then checks delivery of a frame callback after signaling it. It reattaches the same wl_buffer, expects two distinct release points, then destroys a pending attachment on another surface and verifies release while its acquire point is still unsignaled. Run under the compositor’s private Wayland socket. A session without the timeline protocol reports that immediately. Record the kernel, driver, GPU, node and output separately from software test results.

The in-process wire tests exercise the real Strata surface hooks and linux-dmabuf/DRM timeline protocol objects using a private socket. Two pollable file descriptors model independently completing planes. The mock validator accepts them without passing them to EGL. The release-fence unit tests exercise transfer, completion, failure and multiple command streams.

```sh
cargo test --locked --profile preview --bin strata-shell client_sync::tests -- --ignored --test-threads=1
cargo test --manifest-path vendor/smithay/Cargo.toml -p smithay --lib --no-default-features \
  --features backend_drm,wayland_frontend,renderer_gl buffer_reads::tests
```

The wire tests require a writable XDG_RUNTIME_DIR with the usual per-user permissions. They create a private Wayland display.

## Checking KMS plane assignments

The normal shell binary can query a DRM primary node without starting a nested session. Supply a card and optionally a connector. The command writes JSON to stdout and returns success when at least one tested primary plane accepts the fullscreen framebuffer.

```sh
cargo build --locked --profile preview --bin strata-shell
target/preview/strata-shell --check-kms /dev/dri/card0 >kms.json
target/preview/strata-shell --check-kms /dev/dri/card0 DP-1 >dp-1.json
```

The report lists connector modes and refresh rates in millihertz, available VRR properties, plane roles, formats, compatible CRTCs and input fence properties. The probe imports an XRGB8888 dumb allocation through PRIME on a second DRM file description. For each compatible route it tests a fullscreen primary, then each eligible overlay at its native buffer size and stretched to the output. All atomic requests from this command use `TEST_ONLY`. A real display server can retain DRM master and the kernel may return a permissions error. Preserve the reported errno when recording hardware results. Acceptance concerns the tested buffer, mode and geometry. A tiled client buffer or different modifier needs its own check.

### Profile committed client buffers

Start Strata under its usual nested Wayland host. Choose a DRM primary node and an optional connected output, then start a DMA-BUF client on Strata's own Wayland socket during the profile.

```sh
python3 tools/profile-shell.py --mode native --frames --seconds 20 \
    --kms-card /dev/dri/card0 --kms-connector DP-1 --output /tmp/strata-kms \
    -- target/preview/strata-shell
```

Read `kms-clients.jsonl` alongside the frame trace. Each sampled buffer records its FourCC, modifier, sizes, flags, pitches, offsets, worker time in microseconds and the kernel's result for each tested geometry. The worker tests fullscreen placement on a primary plane and native-size or stretched placement above a reference primary. Actual scene occlusion, transforms, output color and effects are additional constraints for promotion. The profiler issues only atomic `TEST_ONLY` requests.

The optional post-commit hook observes applied DMA-BUF attachments, suppresses repeats among the last 32 delivered buffers, and offers samples to a four-entry queue without waiting for space. The worker owns the import, topology query and atomic checks. A buffer record includes the number of samples dropped before it. An orderly shutdown emits the totals. A busy queue can omit a buffer, and SHM-only clients yield no buffer records. On setup failure an unavailable card is reported in the trace and the nested compositor can continue rendering.

### VKMS writeback regression

Use a dedicated VKMS instance with an active virtual output, writeback enabled and only the primary plane in use. The ignored test submits real frames on that virtual card. It sends producer buffers over the Wayland socket, commits them on client surfaces, checks the imported layout with GETFB2, and submits the attachments to KMS. Each capture holds them through the writeback fence and matching CRTC page flip, restores the previous routing, and verifies the client receives its buffer releases. An active Linux framebuffer console on the guest virtual output is sufficient.

```sh
mkdir -p /tmp/strata-vkms-captures
STRATA_VKMS_TEST_CARD=/dev/dri/card0 STRATA_VKMS_EXPECT_OVERLAY=1 \
STRATA_VKMS_CAPTURE_DIR=/tmp/strata-vkms-captures \
cargo test --locked --profile preview --bin strata-shell \
    kms::writeback::virtual_output_pixels_match_primary_and_overlay_frames \
    -- --ignored --exact --nocapture
```

Run once with the VKMS module parameter `enable_overlay=1`, then on a fresh instance with `enable_overlay=0` and `STRATA_VKMS_EXPECT_OVERLAY=0`. Both runs compare every captured RGB pixel to a coordinate-based reference. The overlay run checks the small buffer as a fullscreen primary candidate and captures its native-size overlay over a separate primary buffer. The test also captures the equivalent image precomposed on the primary plane. `STRATA_VKMS_CAPTURE_DIR` is optional. Use separate capture directories to keep both runs.

The default source origin is (3, 1) inside a padded allocation. Set `STRATA_VKMS_CLIENT_OFFSET=0` for the control with the same padded stride. Unmodified VKMS in Debian Linux 6.12.117 and 7.3.6 accepted the nonzero offsets and then produced shifted pixels. Fedora 7.3.8-300.fc45 also failed the nonzero-offset comparison in both virtual configurations; both zero-offset controls matched. An offset-related failure on those versions is reproducible. The capture directory includes PNGs and the live client profiler's JSONL reports.

Run the PRIME ownership regression on the dedicated VKMS card as well. It covers aliased and distinct two-plane handles, partial imports, rejected modifiers and concurrent imports. It also checks two NV12 framebuffer layouts by querying them back when the virtual driver advertises NV12.

```sh
STRATA_VKMS_TEST_CARD=/dev/dri/card0 \
cargo test --locked --profile preview --bin strata-shell \
    kms::import::tests::closes_shared_distinct_and_partially_imported_gem_handles \
    -- --ignored --exact --nocapture
```

## Recording a native presentation

Run on a dedicated DRM primary node with a connected, active output and an available DRM master. Select the connector explicitly. Native presentation needs no parent Wayland socket.

```sh
python3 tools/profile-shell.py --mode native --frames --seconds 20 \
    --output /tmp/strata-native-output -- target/preview/strata-shell \
    --kms /dev/dri/card0 DP-1
```

Use `Virtual-1 --allow-software-rendering` on a VKMS guest with llvmpipe. Start a Wayland client on the socket announced by Strata. The two traces distinguish shell frame costs in `frames.csv` from kernel-confirmed submissions in `kms-frames.csv`. The latter includes the CRTC, kernel flip sequence and timestamp, transfer wall time, atomic commit-to-event wall time, damaged pixels, repaired scanout pixels, GPU or readback path, and use of an input fence. A quiet output submits no new flips. Native rendering uses the current connector mode. The kernel event timestamp and process durations are in microseconds.

To capture the per-flip trace directly, set `STRATA_PROFILE_KMS_FRAMES` to a new CSV path. When the profiler and native presentation select the same card, the profiler borrows the session’s DRM master for its TEST_ONLY requests. Profiling a different card uses a separate file description. The separate `--kms-card` profiler option tests client plane eligibility. The `--kms CARD CONNECTOR` shell option presents the desktop.

The following helper reads the active XRGB primary in display row order on a dedicated single-output VKMS card. Build it with libdrm development headers. The reader needs GETFB2 access to GEM handles, which requires DRM master or CAP_SYS_ADMIN. Run it from a second process while the shell owns the card.

```sh
cc -O2 tools/profiling/capture-vkms-primary.c $(pkg-config --cflags --libs libdrm) -o /tmp/capture-vkms-primary
/tmp/capture-vkms-primary /dev/dri/card0 > primary.ppm
```

The damage client in this guide accepts `--paired --wait-frame`. Maximize it at output scale one and send newlines. Its first client frame is solid RGB (24, 26, 48). The next frame adds two 60 × 60 rectangles and the third clears them. Capture after each frame callback. Keep the current panel height when comparing client-local coordinates to output coordinates. Closing the compositor with SIGTERM or SIGINT restores the original plane.

### Comparing direct fullscreen scanout with GLES composition

Build the `client-buffer-sync` example and the framebuffer reader. The capture verifier requires Python and Pillow. Use a single active VKMS connector and a Mesa GBM driver that supports DMA-BUF imports.

```sh
cargo build --profile preview --bin strata-shell --example client-buffer-sync
cc -O2 tools/profiling/capture-vkms-primary.c $(pkg-config --cflags --libs libdrm) -o /tmp/strata-read-primary
STRATA_PROFILE_KMS_FRAMES=/tmp/strata-flips.csv target/preview/strata-shell \
    --kms /dev/dri/card0 Virtual-1 --allow-software-rendering
```

Source the app environment printed by that running shell in a second terminal. From the source directory run the collector with permission to read the active framebuffer. Supply a fresh capture directory and a new trace file for each run.

```sh
python3 tools/profiling/verify-vkms-scanout.py /tmp/strata-primary-captures \
    --card /dev/dri/card0 --client "$PWD/target/preview/examples/client-buffer-sync" \
    --reader /tmp/strata-read-primary --kms-trace /tmp/strata-flips.csv
```

The client alternates fullscreen PRIME attachments with a shared-memory frame, adds and removes a child surface, and supplies a PRIME buffer with a nonzero offset. It checks retired attachment releases and requests a callback without changing the visible buffer. The collector captures the active framebuffer after each acknowledgement, compares every RGB pixel and checks the kernel-confirmed transfer path. Re-run the verifier with only the capture directory for offline verification.

Set `STRATA_PROFILE_KMS_COMPOSE_ONLY=1` on the shell to establish a fully composited control and pass `--compose-only` to the verifier. On the software renderer, set `STRATA_PROFILE_KMS_GLES=1` to measure drawing into exported scanout buffers with GLES. The default software transfer reads repaired rectangles. Hardware rendering uses GLES for that transfer. The KMS trace records `direct` on a client flip with zero compositor transfer and repair pixels. Unchanged direct frames keep the previous KMS sequence number. The ordinary frame trace labels this path `direct-scanout`.

The `replace-vkms-framebuffer.c` fixture exercises shutdown after the original framebuffer disappears. Run it only in a disposable single-connector VKMS guest. It holds a temporary framebuffer while Strata starts, removes it on the `x` command, then restores the original CRTC on `q` after Strata exits.

### Verifying fullscreen subsurface overlays

Start the native shell and build the reader and client as in the fullscreen scanout example. On a dedicated single-output VKMS guest, enable overlay planes with the module parameter `enable_overlay=1`. The test uses debugfs and needs permission to capture individual DRM framebuffers and read the CRTC CRC. Source the shell’s Wayland environment, then run the following from the source directory.

```sh
python3 tools/profiling/verify-vkms-overlay.py /tmp/strata-overlay-captures \
    --trace /tmp/strata-flips.csv --client "$PWD/target/preview/examples/client-buffer-sync" \
    --reader /tmp/strata-read-primary
```

The client makes twelve commits. It adds an opaque child, requests a callback without changing either buffer, moves the child, replaces each buffer separately, requests scaling, changes stacking order, clips the child and removes it. The collector reads each active plane by ID. It compares the pixels against generated references, then independently compares the kernel’s blended CRTC CRC against the expected full image. Lowering the child behind its fullscreen parent must retire the overlay and present the parent directly. Raising it again must restore the overlay on a compatible output. A callback on an unchanged plane pair must use the preceding flip. The collector also checks releases and framebuffer reuse across movement and replacement. Results include full-resolution PNGs, the individual primary and overlay images for promoted frames, plane state and per-stage receipts. Recheck a saved capture on any machine with Pillow using `python3 tools/profiling/verify-vkms-overlay.py CAPTURE_DIRECTORY --trace KMS.csv --recheck`.

The standard clip moves the existing child partly off the left edge. Pass `--clip-corner top-left` or `--clip-corner bottom-right` to either plane verifier to replace that child with a two-dimensional color pattern and exercise both axes. The reference crops each axis from the full client image. Plane readback checks the KMS source origin, sampling size and visible destination against that reference. Both the single-output and mirror verifiers accept `--scale-120`, for example `--scale-120 150` with a 125% desktop. Mirrored receipts record the scale and corner so the offline check can reproduce the expected pixels.

Set `STRATA_TEST_OFFSCREEN_PARENT=1` in the replay client’s environment to put the animated DMA-BUF child beneath a mapped one-pixel SHM parent at (−101, −57). The replay compensates the child’s position so the screen references and clip commands still apply. At 150% scale the negative parent offset lands on half pixels, which exercises rounding after ancestor offsets have been added. Replaying with composition forced checks the same pixels independently.

Set `STRATA_TEST_OCCLUDED_CHILDREN=128` in the replay client's environment to keep 128 mapped one-pixel SHM subsurfaces below the opaque fullscreen root. Each has a distinct buffer resource. This stresses fallback-tree ownership while preserving the reference images and expected plane assignments. The replay accepts counts from zero through 1024 and defaults to zero.

Use `--mode primary-only` in a VKMS instance booted with `enable_overlay=0`. Use `--mode composed` when the shell runs with `STRATA_PROFILE_KMS_COMPOSE_ONLY=1`. Pass `--shell-pid PID` to measure the shell process’s CPU ticks between replay commands and callbacks, and its proportional set size at each callback. Choose a fresh capture directory and trace file for each run. The KMS trace records the number of plane tests and rejections since the preceding confirmed flip.

### Fractional scanout, live configuration and input

The overlay client reads the actual `wl_output.mode`, xdg-shell configure and `wp_fractional_scale_v1.preferred_scale`. It allocates a native-resolution parent and child and sets their logical viewport destinations. On a dedicated 1024 × 768 VKMS instance, set **Display scale** to 125% and pass `--scale-120 150` to the overlay verifier. For 150% and 175% use 180 and 210 respectively. Receipts contain the physical backing dimensions and logical configure. The collector reads the kernel’s source rectangle before comparing a framebuffer with the visible image.

To exercise live changes, start at 100% and pass `--live-scale-config /path/to/test-session/strata-shell/settings.json` to the same command. Use the running test compositor’s isolated configuration. The verifier switches to 125%, 150%, 175%, then back to 100% with the fullscreen client still open. At each switch it waits for the new configure and preferred scale, captures the composited old buffers, and lets the client attach replacements. It restores the starting setting when the workload exits. Each intermediate capture includes plane state and the displayed CRC. The existing `--recheck` command verifies these recordings offline.

For an input regression, run a private nested output at 1024 × 768 and capture a Wayland client’s protocol traffic. The recorded fixture used `WAYLAND_DEBUG=client weston-eventdemo --no-border --width=1400 --height=950 --log-motion` with the surface origin at (0, 32) logical units. Send pointer motions to physical (200, 200) and (995, 700), then a touch down and motion at the same points. Check the coordinates at 125% with the following command. Supply `--start`, `--end` and `--origin` for other placements.

```sh
python3 tools/profiling/verify-fractional-input.py client-wire.log --scale-120 150 --origin 0,32
```

## Profiling label paint and switcher textures

Run the warm label and icon workload in an optimized shell test build with the Yaru icons available. It paints 31 calendar numerals, six labels and a separate eight-icon row at 100%, 125% and 175%. Each reported sample averages 100 repaints. Seven samples follow a warm-up. The output includes nanoseconds per repaint, an RGBA buffer digest and cumulative retained layout bytes. The elapsed time includes clearing the target. For build comparisons, use the same installed fonts, icon data, CPU affinity and build profile.

```sh
cargo test --locked --profile preview --bin strata-shell shell_label_and_icon_paint -- --ignored --nocapture
```

The foreground sprite test uses EGL to compare a 13-sprite page plus an overlapping sprite against 14 independent texture draws. It exercises clipped edges, variable alpha, reversed positions and the GLES path with instancing disabled. Run it with the same EGL configuration used by the compositor.

```sh
cargo test --locked --profile preview --bin strata-shell ordered_pages_match_individually_composited_textures -- --ignored --nocapture
```

The label and sprite evidence archive includes the keyboard replay, six GTK4 clients, Weston fixture, GLES call recorder, raw traces and selected-window screenshots. Its report recomputes paint timings, main-thread CPU, texture transfer sizes, draw counts and pixel differences. The switcher replay verifies the selected title on the host before accepting the screenshot. The frame CSV measures CPU wall time through submission. The GLES call recorder counts actual uploads and instanced draws for the physical badge heights used by this fixture.

### Mirrored native scanout

Use a dedicated VKMS card with two connected outputs, each routed to a separate active CRTC with a primary plane. The installed kernel must support VKMS configfs for a custom topology. In a disposable guest, load `vkms` with `create_default_dev=0`, mount configfs, and run `tools/profiling/create-vkms-mirror.sh dual both-overlays`. A framebuffer console can supply the initial active modes. Use `first-overlay` in a fresh guest for the asymmetric case. Use matching active pixel dimensions. With a distinct overlay on each controller, launch the regular compositor and point the verifier at its Wayland socket.

```sh
STRATA_PROFILE_KMS_FRAMES=/tmp/mirror.csv target/preview/strata-shell \
    --kms /dev/dri/card0 Virtual-1 --mirror Virtual-2 --allow-software-rendering &
shell_pid=$!
# Source the environment file printed by the compositor before starting the client.
python3 tools/profiling/verify-vkms-mirror.py /tmp/mirror-captures \
    --trace /tmp/mirror.csv --client target/preview/examples/client-buffer-sync \
    --reader /tmp/strata-read-primary --shell-pid "$shell_pid" --overlays
```

Each of twelve stages checks both CRTC CRCs, every visible RGB pixel reconstructed from the active planes, shared framebuffer IDs, and the event from each selected controller. A callback-only commit must retain both previous events. Omit `--overlays` on a card with an overlay on just one controller to exercise the GLES fallback. For a forced GLES control, set `STRATA_PROFILE_KMS_COMPOSE_ONLY=1` on the shell and pass `--composed` to the verifier. On llvmpipe, `STRATA_PROFILE_KMS_GLES=1` selects the DMA-BUF scanout transfer. Optional process samples record CPU ticks between client operations and acknowledgements and PSS at each acknowledgement.

For an offline pixel comparison, pass `--recheck` with the original mode flag and KMS trace. The `mirror_events` field contains one `CRTC:sequence:event_us` triple per additional controller, separated by vertical bars. Single-controller traces leave this field empty.

### Measuring GLES program links

Start from a nested Wayland desktop. The recorder launches Quick Settings repeatedly, first with Strata’s cache disabled, then with an empty Strata cache, then in alternating source and reload pairs. All runs share the same private XDG cache directory for the driver. The first launch allows the ordinary driver cache to warm. Each launch gets its own settings and state. Pass `--allow-software-rendering` for llvmpipe.

```sh
python3 tools/profiling/profile-program-cache.py --shell target/preview/strata-shell \
    --output /tmp/strata-programs --runs 5
```

The recorder saves raw shader-link logs, frame CSVs and a JSON summary. First-visible time runs from process launch until the recorder observes the first submitted Quick Settings frame at a 5 ms polling interval. Process CPU, PSS and peak RSS are sampled at that observation. Link times include cache reads on hits and compilation, linking and binary export on misses. Uniform location lookup and the subsequent draw are measured separately from the link interval. On a private Weston input fixture, `--capture "$XDG_RUNTIME_DIR/input.pipe"` also records the settled shell image after the measurements.

For a native KMS session, set `RUST_LOG=error,gles_programs=debug` to trace the same per-program `route` and `link_us` fields. A native trace can be correlated with `STRATA_PROFILE_FRAMES` and `STRATA_PROFILE_KMS_FRAMES`. `STRATA_PROGRAM_CACHE=0` disables Strata’s binary store for a source-link control. The driver continues to manage its own cache. A fresh XDG cache root isolates different runs.

The store uses 1,024 slots and accepts binaries of at most 128 KiB. Each entry contains a SHA-256 identity derived from the GLES vendor, renderer, driver and shading language versions and the exact vertex and fragment source bytes. Independent checksums cover that identity, the format and the binary. Slot collisions, changed sources, driver upgrades, invalid formats, unsupported contexts and failed filesystem operations all allow linking from source. A lazy writer publishes complete files by atomic replacement. Its bounded queue can skip a write while busy. The render thread retains the linked GL program in that case.

### Measuring native plane damage

Run `strata-shell --check-kms /dev/dri/card0` on the dedicated test device. The `damage_clips` field reports support for each plane. Set `STRATA_PROFILE_KMS_FRAMES` to a CSV path when starting the native session. For the control run set `STRATA_PROFILE_KMS_NO_DAMAGE_CLIPS=1`. Use the same client workload, connector and display mode on both runs.

`damage_pixels` records visible changes. `repair_pixels` includes any additional work for the selected swapchain slot. `damage_rects` and `damage_clip_pixels` describe the hint submitted on the primary planes. `damage_blob` is its kernel ID, `damage_planes` counts the receiving planes, `damage_blob_created` records allocation on a cache miss, and `damage_hint_rejected` records a successful retry without the hint. The kernel can still choose to update the entire image.

The plane inspector reads the active blob directly and prints one JSON object per active plane. The primary capture tool reads the selected linear framebuffer into an RGB PPM. Both tools use libdrm.

```sh
cc -O2 tools/profiling/read-kms-damage.c $(pkg-config --cflags --libs libdrm) -o read-kms-damage
cc -O2 tools/profiling/capture-vkms-primary.c $(pkg-config --cflags --libs libdrm) -o capture-primary
./read-kms-damage /dev/dri/card0
```

The damage-clips evidence archive includes the guest workload, QEMU monitor capture, per-frame receipts, driver traces and original/restored plane states. Recheck the captured images and measures with Python and Pillow. Pass the extracted capture directories to `tools/profiling/report-kms-damage.py`.

### Native frame preparation during a page flip

Use the regular native KMS entry point with dynamic triple buffering enabled and set `STRATA_PROFILE_KMS_FRAMES` to a fresh path. Run the damage client with `--burst`. Its initial frame establishes the window. Each newline submits seven further commits, spaced by a round trip and an 8 ms pause. It verifies callback order and reports the last frame only after all seven callbacks arrive. Set `STRATA_PROFILE_CLIENT_CALLBACKS` for the client to log each frame number, the time before preparing its buffer and the time it received its callback, in monotonic microseconds. Set `STRATA_PROFILE_KMS_SERIAL=1` on the shell for a control that keeps the adaptive dispatcher and GLES target settings while forcing synchronous KMS confirmation.

The KMS trace includes presentation timing. `flip_wait_us` measures time spent collecting the DRM events on the reader thread. `lookahead_start_us` timestamps the start of preparing the next snapshot, and `lookahead_us` covers the portion of that preparation observed before collection of the previous flip. `event_observed_us` records when userspace confirmed the group's events. Absolute timestamps use the kernel's monotonic clock when the DRM device advertises it. For native frames eligible for overlap, the desktop render trace records completion of the submission work. Use the KMS trace for confirmed display events and feedback timing. For a mirror group, compare preparation against the latest kernel event across all its CRTCs. The `precollected_crtcs` column counts confirmations already consumed by a nonblocking probe. Zero includes frames submitted without a probe. With `--kms`, `report-output-queue.py` reports partial and complete probes, and measures how much successor preparation overlapped an outstanding mirror flip after a partial probe. Older traces report this field as null.

The kernel regression below uses two active VKMS connectors named Virtual-1 and Virtual-2 with equal pixel dimensions and different refresh rates. It submits 64 commits, probes when DRM first reports a readable event, and hands the collected events to a waiting thread. Each commit must have a newer sequence on both controllers and at least one probe must find a partial group.

```sh
STRATA_VKMS_TEST_CARD=/dev/dri/card0 cargo test --profile preview --bin strata-shell \
  staggered_mirror_events_survive_transfer_to_the_waiter -- --ignored --nocapture
```

`report-kms-lookahead.py` reads the capture directory for each arm. It verifies each delivered batch's image against separately paced reference frames, checks callback ordering and CRTC sequences, and bounds overlap by the kernel event timestamps. The evidence archive includes the guest setup, workload, KMS and callback traces, raw PNGs, CPU ticks and PSS samples.

### Packed sprite atlas replay

The six-window replay in the sprite atlas evidence bundle records GLES texture uploads and draws for window-switcher badges. Both runs use the same Yaru icons, window order, fixed wall clock and output scale. The host waits for each selected title before capturing its framebuffer. From the extracted evidence, the following command checks the complete RGB captures at 125% and counts the work through the sixth selection.

```sh
python3 shipping/tools/profiling/report-sprite-atlas.py settled-baseline-1.25 shared-1.25
```

The CSV records a monotonic timestamp, PID, TID, texture name, width, height, call and argument. The test tracer restricts rows to the two badge heights used by the fixture. An image with pixel data contributes width × height × 4 bytes. A subimage contributes the uploaded area × 4. Instanced draws record the instance count, and non-instanced triangle draws record the vertex count. The notification and dismissal captures participate in pixel comparison after the GLES measurement interval. The evidence also contains a repeated-icon workload, a forced shader rejection, and dispatch, render and sampled process-memory measurements.

### Shell raster upload and damage replay

Frames recorded with `--frames` include `overlay_uploads` and `overlay_upload_bytes`. These count successful GLES transfers for the main RGBA shell raster. A reused texture contributes zero. The counters exclude client buffers, wallpaper, blur targets, foreground sprites and separately imported transition sources. The separate `banner_underlay_uploads` and `banner_underlay_upload_bytes` columns count transfers for shell content under an overlapping notification. A first import counts the whole lower raster. Subsequent snapshots can reuse the texture or upload changed regions. Per-view reports sum these counters for submitted frames when the columns are present.

The optional `client_shm_uploads` and `client_shm_upload_bytes` columns count client SHM copies into the sampled Vulkan path only, excluding instance records and row padding. A zero for a composed or PRIME frame does not measure GLES client transfers. Use `damage_pixels` for changes from the last presented output and `repair_pixels` for the actual redraw including that swapchain image’s age.

The overlay damage evidence bundle contains fresh shell processes at 125% and 175%. A private nested Weston seat alternates Left and Right in the open calendar. Each sample waits for a submitted frame and the expected focused date. The tracer observes texture calls on the GLES dispatch table. The first two presses warm the renderer. Run the checker from the extracted bundle to compare the 24 remaining observations and all four full RGB host captures.

```sh
python3 shipping/tools/profiling/report-overlay-uploads.py bench-base-a-1.25 bench-ship-a-1.25
```

`render_ms` includes host submission. `observed_ms` includes the tool reading back the compositor's focus state. The Linux scheduler supplies process and dispatch CPU runtime. PSS comes from the compositor's smaps_rollup after the focus change. The program checks the recorded frame counters against GLES transfers during each input interval. Use a settled scene with no unrelated texture uploads for this cross-check.

### Rounded control paint

The CPU workload in the rounded control evidence bundle sends 540 alternating calendar-selection keys on a private 175% output while `profile-shell.py` records process CPU stacks or heap allocations. Separate settled navigation runs measure dispatch-thread CPU per selection. The shape microbenchmark renders five shapes into a preallocated premultiplied RGBA raster at 125% and 175%. It rotates implementation order and computes a checksum after each timed series. The shell toolkit tests compare the complete raster against the per-pixel coverage equation and the span blender against scalar source-over. Run those tests from the source tree.

```sh
cargo test --locked --profile preview --bin strata-shell shell_ui::rounded::tests
```

The bundle's `report.py` recomputes the medians and verifies captured pixels, GLES transfer counters, kernel checksums and rank tables. The raw heap recordings distinguish outstanding bytes from cumulative allocation traffic.

### Measuring shell raster allocation traffic

Use `--components` to include CPU raster acquisition in the component trace. The `shell-raster` rows record the number of RGBA bytes and distinguish fresh allocation from zeroing and reusing a released vector. The component summary totals the bytes for each event. Older traces keep their existing timing summaries.

Use `--through TEXT` on a CPU or heap recording to restrict the owner table to stacks passing through a matching symbol in the measured binary. Matching includes inline frames and uses a literal substring. Recursive matches count once. For example, `live --through 'SurfaceTreeSnapshot>::capture'` measures bytes still live from allocations made during Wayland tree capture. Percentages use the matching sample weight. Combine it with `--owner` for paths within one owner.

The ranker also reads `.zst` CPU profiles and heap checkpoints directly using the `zstd` command. Pass the archive path wherever the ranker takes a profile. The current and earlier heap checkpoints can use different compression formats. Keep the matching unstripped binary available for symbolization.

For gperftools recordings, rank only the allocations recorded between two ordered checkpoints from the same process. Both checkpoints use cumulative byte counts. The ranker subtracts them by complete allocation stack before assigning each new byte to one owner.

```sh
python3 tools/profile-ranks.py target/preview/strata-shell /tmp/strata-heap/heap.0002.heap allocated --since /tmp/strata-heap/heap.0001.heap
```

The raster pool evidence includes a 100-selection replay with checkpoints immediately before and after the measured keys. A separate native allocator hook counts full-sized allocations independently of the component trace. The timing comparison uses the system allocator and observes the focused date and submitted frame for every measured key.

### Counting compositor draws during sparse updates

The shell layer culling evidence includes a GLES call recorder and a calendar input replay. Each run sends two warm-up keys followed by 24 measured keys. It waits for the focused date and a submitted frame on each key. The recorder emits a row per ordinary or instanced draw with a monotonic timestamp. An instanced draw counts as one API call regardless of the number of instances. Draw counts cover the input-to-observation interval. For this workload the clock and weather are fixed so each measured interval contains one submitted frame. Compare two recorded runs with the profiler from the source tree.

```sh
python3 tools/profiling/report-overlay-uploads.py --draws reference-trace-1.75 ship-trace-1.75
```

The report checks selections, scaling, upload counters and full output pixels before reporting the median. An upload-only trace can be read by omitting `--draws`. The evidence includes separate timing replays without draw recording, paired-surface damage with Quick Settings open and closed, and native VKMS framebuffer captures.

The weather replay uses a private session bus and a local GNOME Weather search provider. It waits for a populated calendar, switches animation on and off, moves the date selection, changes fractional scale and closes the calendar during motion. The evidence includes ordinary animation captures and a second run with three fixed shader phases for exact cross-build RGB comparisons. Check the live frame trace and pixels with the following command from the source tree.

```sh
python3 tools/profiling/verify-weather-damage.py animated-ship
```

### Idle renderer with shell popovers open

Use `profile-client-cadence.py --view calendar`, `--view quick-settings` or `--view quick-settings-compact` to keep that surface visible above the mapped test client. The profiler confirms the visible surface through the shell inspector and records its logical bounds. After warm-up, idle mode samples Linux per-thread CPU runtime and scheduling slices while the client holds no outstanding callback. It then requests another damaged frame and waits for the Wayland callback. With tracing enabled, the sample also counts render evaluations and actual submissions. For example, on a private nested Wayland display run the following from the source tree.

```sh
python3 tools/profiling/profile-client-cadence.py --shell target/preview/strata-shell \
  --client /tmp/strata-damage-client --view calendar --mode idle --seconds 4 --output calendar-idle
```

Add `--allow-software-rendering` for a software GLES fixture. Use `--no-frame-trace` for CPU measurements. In static mode the same client keeps requesting callbacks with identical pixels. In damage mode each callback follows a visible commit. The source and build instructions for the client are in the callback profiling section above.

Use `--samples 24` to repeat a workload without restarting the shell or remapping the client. With `--mode idle`, each sample includes a fresh warm-up, quiet interval and first damage-to-callback measurement. When a refresh-rate FIFO is in use the profiler repeats the requested number of samples at each announced rate.

### Inspecting allocations within one owner

Copy a symbol from the ordinary rank table and pass it to `--owner`. Each row shows a symbolized path from the allocation to that owner, including inline frames. The weights add up to that owner's original total. Percentages use the owner total as their denominator. For example, run this against two cumulative heap checkpoints from the same shell process with its matching binary.

```sh
python3 tools/profile-ranks.py ./strata-shell heap.0002.heap allocated \
  --since heap.0001.heap --owner '<strata_shell::shell::Shell>::buffer'
```

### Measuring desktop-entry discovery CPU

The `profile-app-catalog` example calls the shell worker’s discovery routine against the current XDG data roots. It warms the filesystem and desktop-entry caches with one scan and reports elapsed time and Linux thread CPU microseconds for each subsequent scan. Pass `--cold` as the first example argument to rebuild the desktop-entry cache for every sample while the filesystem cache stays warm. The optional second argument writes the complete resolved catalogue, including launch arguments, translations and ordering. This makes it possible to check results across builds alongside the timings.

```sh
cargo run --locked --profile preview --features settings-app --example profile-app-catalog -- 25 catalog.txt > scans.csv
```

For comparisons, pin both builds to the same CPU, use the same XDG roots, locale and executable search path, and alternate run order. The tool checks that the resolved catalogue stays stable within a run. The measured interval covers discovery, including executable availability checks. A cold scan also parses the entries and constructs the sorted application snapshot. Watch registration, channel delivery and fuzzy index construction run separately in the shell. An idle shell heap recording captures those costs when they occur.

### Idle overview, picker and search

Select `--view overview` to measure a mapped client’s window preview. Static and damage modes wait for actual Wayland frame callbacks. Idle mode leaves the preview unchanged and times the first damaged callback after the quiet interval.

By default `--mode shell-idle` measures a view with no test clients. It records render and dispatch thread scheduling counters and, when tracing is enabled, evaluations and submissions. The inspector confirms the requested page, including the query in search mode. The application grid and search can fully cover client surfaces, so their idle measurements use this mode. From a nested Wayland session, for example, run the following against the optimized build.

```sh
python3 tools/profiling/profile-client-cadence.py --shell target/preview/strata-shell \
  --mode shell-idle --view search --seconds 3 --samples 3 --output search-idle
```

To measure the cost of keeping a mapped desktop stack, use `--mode shell-idle --view desktop --idle-windows 16 --client /path/to/damage-client`. The recorder opens each floating Wayland window and waits for its first frame callback. All clients keep their buffers and stay quiet throughout the sample. Each sample records the number of live clients. Pass `--cpu-library /path/to/libprofiler.so` to sample the shell during each measured cadence interval. The recorder builds the pthread registration shim with `cc`, warms the client, then opens and closes a gperftools recording around the measured requests or idle period. Each entry in `samples.json` names its own `cpu_profile`. For example, `--mode damage --rounds 128 --samples 2` produces `cpu.prof.0` and `cpu.prof.1`. Rank either with `python3 tools/profile-ranks.py target/preview/strata-shell /path/to/cpu.prof.0 cpu`. The sampling frequency is 500 Hz of thread CPU time. The shim registers each new worker at thread entry, including workers created before the first recording. Linux thread CPU counters in the same sample provide an independent check on which workers were busy.

Use `--heap-library libtcmalloc.so.4` for allocation checkpoints and a separate `--no-frame-trace` run for CPU and PSS.


Add `--no-frame-trace` for a separate CPU run and `--allow-software-rendering` for llvmpipe. The damage client also accepts a single `m` on stdin to issue an XDG minimization request. It emits `minimize requested` after its Wayland round trip. A subsequent newline paints the next frame. The picker can display that frame and acknowledge its callback while the window stays minimized.

To measure a changing window in the settled overview at 125% scale, run the following inside a nested Wayland session. The damage fixture waits for a frame callback after each commit.

```sh
python3 tools/profiling/profile-client-cadence.py --shell target/preview/strata-shell \
  --client /tmp/damage-client --view overview --mode damage --scale 1.25 \
  --paired --samples 2 --seconds 1.75 --output /tmp/strata-paired-preview
```

Add `--floating` to request an unmaximized window. With the standard fixture, `initial_client_size` records the buffer dimensions from its first acknowledged paint. The traced interval is `first_frame_exclusive < frame_id <= last_frame`. Use this interval when matching callback samples to `frames.csv`, excluding opening transitions and warm-up. For CPU per callback, divide the relevant thread's `cpu_ns` delta by the number of timestamps in that sample.

Summarize repeated runs of the same build and workload with `python3 tools/profiling/report-client-cadence.py RUN_A RUN_B`. The report pools submitted frames for the median and nearest-rank p95. It takes the median of per-interval render-thread CPU per completed callback. Older recordings and runs without frame tracing still supply callback rate, thread CPU and PSS. The `traced_intervals` count identifies how many intervals supplied frame costs. Stage summaries group submitted and skipped evaluations separately. Each available scene, composition, output and submission timer has a count, median and nearest-rank p95 in microseconds. These timers measure elapsed render-thread time, including waits. Zero is a measured duration. Missing fields in older recordings are omitted.

### Subsurface positions without frame callbacks

Start the `client-buffer-sync` example with `--position-tree` in a nested or native Strata session. It maps a 480 × 320 SHM parent and an 80 × 40 green child at logical position (24, 32). After `positions ready`, write one command per line. The fixture accepts `position X Y`, `parent`, `child`, `sync` and `desync`, and replies `positions ok` after a Wayland round trip. Closing standard input exits. Capture the host or scanout pixels to observe the presentation separately from protocol acknowledgement.

Use `--stack-tree` to test parent-committed stacking. The 480 × 320 parent contains two overlapping 128 × 96 siblings and an independent 4 × 4 probe. After `stack ready`, send newline-delimited commands and wait for `stack ok` after each. Send `above` or `below` to stage the green sibling relative to orange. Use `under-parent` or `above-parent` to place it relative to the parent. The commands `child`, `parent` and `desync` commit the green surface, commit the parent and desynchronize the green surface, respectively. The `probe` command waits for a frame callback on the separate surface. The overlap at logical coordinate (100, 80) should retain its color across a probe and change when the parent applies the staged order.

To check repair bounds, send `separate` and `parent` to move the orange tile clear of the green tile. Swap their order while separated and inspect the frame profiler for a skipped submission. Send `join` and `parent` to overlap them again. Send `sync` and `patch` to stage a 12 × 8 corner update on green and a 10 × 6 corner update on orange. A sibling reorder in the same parent commit must preserve both patches outside the overlap. At 100% scale the 80 × 64 overlap and the two patches change 5,276 pixels.

For a commit-boundary test, send `desync`, `position 160 96` and `child`. The green child stays at its previous location. Send `position 224 144` and `parent` to apply the latest position. Use frame tracing to measure unchanged commits, old and new damage bounds, and the time to submit consecutive moves. The fixture requests its only frame callback during initial mapping.

### Overlapping subsurfaces in window previews

`overlap-client.c` creates a 9 × 8 grid of Wayland subsurface pairs. Each upper surface has an opaque center and a translucent border. A newline changes all 72 lower surfaces in one synchronized parent commit. The client prints one line per checkpoint after receiving its frame callbacks. Build it with the generated XDG shell bindings used by `damage-client.c`. Use `--child-callbacks` to request a frame callback on each of the 72 lower surfaces, commit them synchronously, and wait for all 72 replies at every checkpoint. Combine it with `--callback-only` for unchanged pixels or with `--cycle-coverage` to move, detach and restack upper surfaces.

Add `--stage-children` to pause a synchronized transaction. After the initial paint, one newline sends the next round of child requests. The client round-trips the Wayland connection and prints `staged N`. A second newline verifies that no callbacks arrived while held, commits the parent and waits for all child callbacks before printing `paint N WIDTH HEIGHT`. This permits a screenshot or a frame-trace check on each side of the parent commit. To measure continuous child callback cadence at different output rates, run `profile-client-cadence.py` with `--mode static --client-arg=--child-callbacks` and the Weston refresh FIFO.

```sh
cc -O2 -I"$build" tools/profiling/overlap-client.c "$build/xdg-shell.c" \
  $(pkg-config --cflags --libs wayland-client) -o /tmp/overlap-client
/tmp/overlap-client --width 415 --opaque
```

Capture the settled overview after each acknowledgement, then repeat in an identical session with the same width and output scale and omit `--opaque`. The two runs submit identical pixel buffers. The hint allows the compositor to skip covered pixels, so comparing the images catches overestimated coverage. Set `--inset 2` to move the lower surfaces farther inside the opaque areas and check how much work the renderer can skip.

Run the same client through the cadence profiler to record render stages and callback cost. Each repeated `--client-arg` supplies one argument. The sample records the resulting arguments alongside its measurements.

```sh
python3 tools/profiling/profile-client-cadence.py --shell target/preview/strata-shell \
  --client /tmp/overlap-client --client-arg=--opaque --mode damage --view overview \
  --scale 1.25 --samples 2 --seconds 1.5 --output /tmp/strata-overlap
```

To isolate sparse changes, add `--client-arg=--damage-cells --client-arg=2`. The fixture advances two separated lower surfaces per commit. A value of 1 advances one surface, and 72 updates the full grid. Each selected surface alternates color independently. Add `--client-arg=--repaint-all` to resubmit the same visible state with fresh buffers for all lower surfaces. This supplies a reference image for testing partial redraws.

### Outstanding Wayland frame requests

Use the damage client built from this source tree. In a nested Wayland session, record bursts against a live preview with the following commands.

```sh
python3 tools/profiling/profile-client-cadence.py --shell target/preview/strata-shell \
    --client ./damage-client --mode burst --floating --view overview --scale 2.5 \
    --samples 3 --seconds 2 --output /tmp/strata-burst
python3 tools/profiling/report-client-cadence.py /tmp/strata-burst
python3 tools/profiling/callback_events.py /tmp/strata-burst/client-events.csv
```

Each burst queues seven commits by default. Set `--burst-size N` on the cadence profiler to exercise 1 through 64 commits per batch. Add `--client-arg=--fragmented` to split each changed 60 × 60 patch into twelve vertical damage rectangles while drawing identical pixels. Use `--client-arg=--repaint-all` in a separate replay to damage the full client buffer for the same paints. At fractional scale, compare complete output images after each callback with that full-repaint reference. Colored interiors alone can miss a stale row of bilinear samples around a patch. The client records each frame request immediately after queuing its commit and again on delivery of its Wayland callback. Both observations use the client's monotonic clock. The callback also records the server's millisecond timestamp, which may be shared by successive callbacks. The report counts individual callbacks, excludes warm-up and reports the p95 and longest observed delay, peak outstanding requests and deliveries taking more than one known output period. This delay includes client dispatch and callback pacing. Physical presentation requires separate presentation feedback or KMS flip evidence.

Add `--trace-callbacks` to a serial, callback-only or mapped-idle run to collect the same events. Burst mode enables client tracing automatically. `--no-frame-trace` disables the compositor trace independently. A callback timeout reports outstanding sequence numbers. The event file can be inspected after interruption, including requests that lack a delivery record. Completed measurement intervals are preserved on a later failure.

A timeout or malformed paint receipt writes `failure.json` in the sample directory while the shell and client are still running. The record includes the received error, Linux thread states, wait channels, CPU scheduling counters, and the last complete rows of the configured client and shell traces. The acknowledgement deadline applies even if the client writes part of a line and then stops.

To measure the allocator cost of retaining these rectangles, run the following from the repository root.

```sh
cargo run --profile preview --example profile-damage-history > damage-history.csv
```

The example constructs real renderer surface state and damage histories. It reports live requested heap bytes after filling each journal and cumulative allocation requests for one further update with and without an outstanding render snapshot. These figures exclude allocator overhead and process-wide memory.

With `STRATA_PROFILE_FRAMES` enabled, `render_queue_us` measures the interval from sending a dispatch snapshot to starting it on the render thread. The column is empty for independent animation and asset redraws. The report includes queue times for dispatch evaluations that skip rendering. Each complete CSV row is flushed in one buffered write so a live profiler can use its frame ID as a barrier.

### Surface coverage during callback-only commits

The overlap client maps a root surface and 72 pairs of synchronized child surfaces. Build it using the same Wayland flags and generated XDG shell bindings as the damage client. Run it inside Strata with `--width 415 --opaque --callback-only` to request another callback on each newline while retaining all buffers. The initial commit paints the surfaces. Subsequent callbacks can exercise visibility computation without changing any pixels.

For a pixel comparison, pass `--cycle-coverage` and send eight newlines after the first paint. The sequence narrows the opaque hints, moves the upper surfaces, reorders them, unmaps and remaps half of them, restores the original arrangement, requests a callback without damage, then changes the lower surfaces’ color. Repeat without `--opaque` to render the same buffers and positions with alpha blending. Compare the complete images at each step once the host has presented them. The hint-only update, original arrangement and callback-only step should reproduce the initial image.

### Measuring shell label fitting

Run the warmed text-fitting workload with the same installed fonts and CPU affinity for both builds.

```sh
cargo test --offline --locked --profile preview --features settings-app --bin strata-shell \
  typography::profile::fitting_shell_labels -- --ignored --exact --nocapture
```

Each `fit` row gives the label case, trial index, elapsed nanoseconds per call over 4,096 fits and the resulting visible string. The cases cover banner titles, action labels, trimmed text, mixed scripts, collapsed whitespace and ellipsis. For the composed cost of six labels, select `typography::profile::application_caption_row` with the same options. It measures both raster and atlas publication at two output scales.

Select `typography::profile::notification_preview_replacements` to measure paragraph wrapping through the shell toolkit. Each `preview` row contains the workload name, trial number and nanoseconds per body across 128 replacements. The status case alternates the first of several short paragraphs. The mixed-script case changes a paragraph and line endings. The unique case rotates through 96 short paragraphs and the long case exceeds the preview cache’s paragraph size limit. Use the regular `--banner-preview` workload alongside these timings to record a live Wayland session.

## Measuring live switcher thumbnails

Run the following inside a private nested Weston test host with its keyboard input module. The fixtures `overlap-client` and `damage-client` are built as described above. The profiler creates a private shortcut binding, maps both clients and holds Alt while sampling the window switcher. It verifies that the inspector exposes two cells with a single focused entry. Use `--input-fifo` if the host’s FIFO lives outside `$XDG_RUNTIME_DIR/input.pipe`.

```sh
python3 tools/profiling/profile-client-cadence.py \
  --shell target/preview/strata-shell --client /tmp/overlap-client \
  --client-arg=--opaque --client-arg=--damage-cells --client-arg=2 \
  --cover-client /tmp/damage-client --view switcher --mode damage \
  --scale 1.25 --seconds 3 --samples 3 --output /tmp/strata-switcher-damage
python3 tools/profiling/report-client-cadence.py /tmp/strata-switcher-damage
```

Set the number of damaged cells to 72 to repaint the whole client grid. Use `--mode idle` to leave the two mapped windows still and measure the next damaged frame after the quiet interval. On a software-rendered test host, pass `--allow-software-rendering`.

## Replaying adaptive output queue decisions

Set `STRATA_PROFILE_OUTPUT_QUEUE` to a new CSV path when starting the compositor. The dispatch thread records one row for each completed snapshot, including snapshots that reuse the displayed frame. Each row identifies the submitted output mode, completion time on the monotonic clock, render-worker wall time, the wait for that frame’s KMS page flip, the dynamic buffering setting, the resulting capacity and the number of snapshots that still await feedback. The nested backend records its EGL submission in the work column. Its KMS wait column is zero.

```sh
STRATA_PROFILE_OUTPUT_QUEUE=/tmp/strata-queue.csv \
STRATA_PROFILE_KMS_FRAMES=/tmp/strata-flips.csv \
  strata-shell --kms /dev/dri/card0 DP-1
python3 tools/profiling/report-output-queue.py /tmp/strata-queue.csv --kms /tmp/strata-flips.csv
```

The reporter checks the recorded queue decisions and replays the same observations counting the entire flip wait toward the budget. Its count of additional expansions describes that counterfactual. The optional DRM trace supplies each CRTC’s vblank sequences and timestamps. Their differences yield a refresh estimate even when many refreshes pass between flips. The group skew measures the interval between the earliest and latest kernel flip timestamps for the same commit. Each controller also reports confirmed flips per second over the observed interval, its longest gap between flips and the number of vblanks between successive confirmations that had no flip. On-demand rendering can leave the same framebuffer on screen through many refreshes. The presentation route counts one confirmed atomic commit per group. With `--frames` or `--gpu` the standard recorder writes these metrics to `kms-summary.json` whenever it finds a KMS trace. A single flip supplies route and skew information. Rate estimates require two confirmations on the same controller. Physical scanout timing requires a hardware run.

To isolate scanout timing from repeated client allocation, build the existing Wayland synchronization fixture with `cargo build --profile preview --example client-buffer-sync`. Run `target/preview/examples/client-buffer-sync --scanout-cadence /dev/dri/card0` inside a native session on that device. It paints two fullscreen DMA-BUFs once, waits for a Wayland frame callback and prints the presented request number after each commit. Send a newline to alternate the buffers, or close stdin to unmap the surface and verify buffer releases. The KMS CSV records which frames actually took the direct route. The fixture waits up to 45 seconds for a frame callback or release. For CPU-emulated guests with expensive software filters, set `STRATA_TEST_CADENCE_TIMEOUT_SECS` on the test client to a positive integer. Give the parent collector time to receive that acknowledgement. The option changes only the fixture's watchdog.

## Comparing visible pixels with submitted damage

The projected-client-damage evidence contains cropped, rotated and reflected Wayland clients at 125% and magnified viewports at 175%. Use the checker on two independent replays of the same input. For example, from the extracted evidence directory run

```sh
python3 tools/profiling/report-pixel-damage.py nested/all/desktop-1-aligned \
    --reference nested/reference/desktop-1-aligned --blocks blocks --exact
```

The tool reconstructs complete RGB images from the initial capture and subsequent PNG patches. A receipt records the frame index, full-image SHA-256, patch bounds, PNG SHA-256 and half-open row interval in the shell frame trace. A null patch reuses the preceding image. The first complete image establishes the output dimensions. The checker counts a pixel once when any color channel changes and compares every reconstructed frame with the independent reference. Update totals exclude initial presentation. Repair pixels include older backbuffer contents that GLES had to restore.

Use `--exact` for workloads whose visible changes should occupy exactly the reported damage area, such as one-to-one texel edits on a settled desktop. Omit it for filtered or animated scenes where valid damage can extend beyond the changed pixels. The reference must use the same scene, clock, input and capture dimensions. With a nested host, allow time for the parent to present after receiving the client callback.

### Client attachment churn

Use `RUST_LOG=client_snapshot=trace` on the shell to trace window and lock-tree texture preparation during a live workload. The `current` route matched the published attachment and damage generation. Its `cached` field records whether this GLES context already had the resulting texture. The `retained` route imported a captured attachment independently after replacement or surface destruction. Run `python3 tools/profiling/report-client-snapshots.py shell.log` for counts by route and buffer size. Dimensions describe the client buffer. A preparation is a cache decision and can involve zero, partial or full upload work. These counters cover composited client textures. A promoted plane and a prepared scene reused during animation bypass this path.

The ignored socket/GLES test `snapshot_churn::retained_shm_textures_preserve_their_pixels_during_sparse_client_churn` checks the pixels of three overlapping generations. It prints preparation times in nanoseconds for ordinary reuse, replacement with an outstanding texture reader, and late import of a superseded attachment. GPU readbacks run outside the measured intervals. Run it with a private Wayland runtime and a working EGL device:

```sh
cargo test --profile preview --bin strata-shell snapshot_churn -- --ignored --nocapture --test-threads=1
```

### Application switcher caption comparison

Run the caption replay in raster and atlas modes against the same nesting host. The capture harness and measured runs are in the application caption profiling bundle. Compare the resulting directories using:

```sh
python3 tools/profiling/report-application-captions.py raster-run atlas-run
```

Each directory contains one PNG per checkpoint and a selections CSV. The candidate also supplies the per-checkpoint inspector JSON. The report compares names, focus and logical geometry when both captures include the inspector tree. It uses output scale and cell bounds to locate the visible caption row, including right-to-left and grouped layouts. Every pixel outside that row must match, and glyph blending may differ by up to two levels per RGB channel. The closed checkpoint checks the complete desktop.

### Measuring full-size switcher icons

Keep caption rendering fixed when comparing icon policies. Set `STRATA_PROFILE_RASTER_SWITCHER_ICONS=1` for the CPU raster and `0` for GLES sprites. The switcher icon evidence bundle includes a nested Wayland replay, six GTK4 clients, a GLES recorder, a shader rejection fixture and raw measurements. After capturing both runs, compare their full output with the inspector-derived icon mask.

```sh
python3 tools/profiling/report-application-captions.py --layer icons raster-run atlas-run
cargo test --profile preview --features settings-app --bin strata-shell typography::profile::application_icon_row -- --ignored --nocapture
```

The image comparison requires exact RGB values outside the visible full-size icons. It allows one level per channel inside them and checks the whole frame when the member row covers the primary row or the switcher closes. The benchmark measures dispatch-side publication and painting from warm assets. Use the frame CSV and process CPU samples from the replay to measure composition and submission separately.

### Comparing retained repair with full composition

Set `STRATA_PROFILE_FULL_COMPOSITION=1` before starting either presentation backend to repaint the entire retained stage and output on composed frames. When a shell change affects a stacked notification, this mode also rebuilds the full backdrop. Idle scheduling, EGL submission and the shell raster upload cache continue to operate normally. Run the same input sequence on the ordinary renderer, then compare the complete frames and switcher inspector states. For notification tests, start with `--run-dialog --inspect` and post a critical notification over the dialog. The frame trace reports `stage_pixels` for composition, `repair_pixels` for output repair, and separate upload counters for each shell raster. For the packaged notification workload, add `--workload tools/profiling/notification-workload.py --workload-arg=--banner-preview` to the profiler options and `--run-dialog` to the shell arguments. At 1280 × 720 the workload’s actionless banner overlaps the dialog at 175% scale. At 125% it misses the dialog. Check for an initial nonzero `banner_underlay_upload_bytes` in the frame trace to confirm that the run exercised the overlap.

```sh
python3 tools/profiling/report-application-captions.py full-run partial-run --exact
```

The switcher repair evidence bundle includes GTK4 opacity controls, Yaru icon and caption traces, keyboard samples and the full compositor frame CSV. It records scene damage and output-buffer repair separately. A repair may include older damage when the backend acquires an older buffer.


To isolate first-to-last switcher moves, use the switcher gap profile bundle. Its keyboard replay alternates Left and Right with Alt held and verifies the selected cell in the shell inspector. It compares the previous renderer, split GLES uploads with one stage scissor, and split uploads with two stage scissors. A separate six-cell cycle measures adjacent selections. The recorded raw RGBA pairs also exercise the raster comparison without driver or presentation work. Run `python3 report.py` inside the extracted bundle to verify all captured frames and recompute the timing and GLES call summaries.

For a D-Bus notification replacement workload, run `tools/profile-shell.py` with `--components` and `--workload-arg=--replacements`. The `panel-pixels` component reports paint, capture and reuse on desktop banner frames. Capture and reuse report the size of the held row data in each event. The component summary sums that field across events. The default run repaints the panel. Set `STRATA_PROFILE_RETAIN_PANEL=1` to measure retention. Use the same shell binary, scale, theme and notification input for both runs. The panel notification evidence bundle includes the complete-frame comparison and per-event scheduler and memory samples.

The `panel-prepaint` trace records `build` when the fitted clock, activity shapes or status icon list changes, and `reuse` when the same logical commands are replayed into a new raster. This is distinct from `panel-pixels`, which records raster work only during banners. Keep the clock within one minute, hide seconds and use the same font, panel style, output scale and session state for comparisons. Check `notification-replacements.json` for title, metadata-only and height-change frame counts, not just component cache hits.

### Checking native adaptive sync

On a disposable VKMS device with active Virtual-2 and Virtual-1 controllers, run the property regression from the source tree. It requires DRM master and releases the card when it finishes.

```sh
STRATA_VKMS_TEST_CARD=/dev/dri/card0 cargo test --bin strata-shell \
  kms::native::adaptive_sync::vkms::writable_crtc_properties_round_trip_through_atomic_commits_and_drop \
  -- --exact --ignored --nocapture
```

This test exercises the writable CRTC properties underneath the connector capability check. The ordinary compositor still requires every selected connector to advertise adaptive sync. Use a variable-refresh monitor for refresh-range, latency, flicker and power measurements. Record the monitor model, driver, mode, client frame cadence, accepted CRTC state and observed presentation intervals.

### Native frame callback cadence

Run the `client-buffer-sync` example with `--scanout-cadence CARD` inside a native Strata test session. Each newline alternates between two prepainted fullscreen PRIME buffers. A line containing `callback` requests a frame callback on the existing attachment. End of input unmaps the surface and checks both buffer releases. Set `STRATA_PROFILE_CLIENT_EVENTS` to a new CSV path to capture the commit and callback observation times and the millisecond timestamp supplied by the compositor.

In an output queue recording, `callback_clock` identifies the pacing signal available for each completed dispatch snapshot. The values are `page_flip` for a newly confirmed native presentation and `timer` for other completions. A snapshot can complete with no client waiting. The output queue report counts completions by clock when the recording contains the column. Use the client event stream to measure actual callback deliveries. For mirrors, compare each client observation to the last participating CRTC's event.

### Quiet lock screens

The lock profiler launches a fullscreen nested shell with a private configuration and a test session-lock client. It samples three quiet intervals while the output shows a blank lock, a mapped lock surface and the blank frame after removal. It also checks repaint, callback-only requests, live 125% scaling and unlock. A mapped desktop client waits for its pending frame callback until the desktop returns.

Use `--residency` to compare the desktop, confirmed black lock and resumed desktop at the same output size and scale. The client requests a frame while locked. The profiler checks that it remains pending, then measures the time from unlock to its first callback. The `--seconds` interval lets the compositor settle before sampling each state. The resulting `residency.json` records process PSS and peak RSS in KiB, confirmation and callback times in milliseconds, and the three checkpoint paths when `--heap-library` is supplied. Collect timings in separate runs without heap instrumentation. The callback measures delivery through the compositor. Physical display latency requires a separate measurement.

Pass `--base-config FILE` to use a specific wallpaper or blur pipeline. Use absolute paths for external assets. The profiler fixes scale to 100%, hides setup hints and binds F8 to the screensaver action in its private configuration. The effective settings are recorded in `settings.json`. Run the callback, partial damage and background-commit workloads separately from `--residency`.

Build the test locker alongside the damage client from the client cadence fixture. Run these commands from the repository root.

```sh
xml="$(pkg-config --variable=pkgdatadir wayland-protocols)/staging/ext-session-lock/ext-session-lock-v1.xml"
wayland-scanner client-header "$xml" "$build/lock.h"
wayland-scanner private-code "$xml" "$build/lock.c"
cc -O2 -I"$build" tools/profiling/lock-idle-client.c "$build/lock.c" \
    $(pkg-config --cflags --libs wayland-client) -o "$build/lock-idle-client"
```

On a private Weston test host, provide the keyboard input FIFO and a host capture command that writes a cursor-free output image to stdout. The test uses its own temporary directory to resolve the locker executable.

```sh
python3 tools/profiling/profile-lock-idle.py --shell target/preview/strata-shell \
    --locker "$build/lock-idle-client" --client "$build/damage-client" \
    --input-fifo "$XDG_RUNTIME_DIR/input.pipe" --output lock-idle \
    --allow-software-rendering --capture "$capture_command"
```

Pass `--background-commits 64` to map a second desktop client while the lock surface is visible. It waits for a Wayland roundtrip after each buffer commit. The original client still has a frame callback pending until unlock. The recorder saves `background.json` with CPU time for the 64 measured commits. The dispatch write count includes four warmup commits and 150 ms for outstanding work to finish. When queue tracing is enabled, the recorder also checks for zero output completions during the interval. It samples the host pixels after the final hidden commit. Add `--heap-library /path/to/libtcmalloc.so` in a separate run for heap checkpoints immediately before and after the measured commits. Use the uninstrumented run for CPU comparisons.

Each interval records thread CPU time, scheduler slices, PSS and the number of output-queue completions. The profiler checks that the revised shell submits zero quiet snapshots. Pass `--baseline` when measuring a previous build and `--no-queue-trace` for a separate CPU control. The recorder saves full-output images and the locker's frame acknowledgements alongside the samples.

Pass `--callback-frames 60` to measure a locker that requests its next frame immediately after each acknowledgement. Three batches cover the root surface, a synchronized tree with overlapping children and the root at 125% scale. The recorder checks that moving, restacking, damaging and detaching children still produce completed render requests, and compares their full-output pixels. Each batch in `callbacks.json` records the Wayland callback timestamps, per-thread scheduler counters and PSS. Queue tracing also records the completed snapshot count. Use the same fixture and option with `--baseline` for a previous build.

The lock recorder includes `dispatch_writes` in each quiet interval in `samples.json`. It reads the Wayland dispatch thread’s `syscw` from Linux procfs immediately around the CPU sample. Compute writes per second with `dispatch_writes * 1e9 / elapsed`. A zero count can coexist with timer wakeups. The thread still supervises the locker and checks scheduled Night Light changes. Compare queue completions in a traced replay and use `--no-queue-trace` to measure an ordinary idle session.

Pass `--damage-frames 40` to alternate fresh buffers on two overlapping 64 × 48 lock-screen widgets at 100% and 125% output scale. The recorder saves each batch's scheduler counters, PSS and callback timestamps in `damage.json`. It also checks four paint states, moves both widgets offscreen, replaces a hidden buffer and removes the widgets. Combine it with `--callback-frames 5` to exercise movement and restacking while visible. Use `STRATA_PROFILE_FRAMES=/absolute/path/frames.csv` to collect the lock rows' current damage, buffer repair and submission decisions. The zero-based `first_frame` and `frame_count` fields identify each batch's rows. Set `STRATA_PROFILE_FULL_COMPOSITION=1` for the full-redraw control. For timing runs, unset both profiling environment variables and pass `--no-queue-trace`.

To profile a single locker interaction, add `--callback-frames 1 --profile-edit children` and pass `--cpu-library /path/to/libprofiler.so` or `--heap-library /path/to/libtcmalloc.so`. The other edit names are `move`, `restack`, `damage` and `detach`. The interval starts immediately before the locker command and ends after its Wayland frame callback. The PNG capture falls outside the interval. Set `STRATA_PROFILE_FRAMES` to a CSV path to record the corresponding frame indices in `edit-children.json`. The JSON names the CPU recording and heap checkpoints when enabled. A failed edit records its error and preserves any available profile names. For comparable wall-clock measurements, run the same edit in a separate session with stack sampling and heap tracing disabled.

Pass `--lock-alpha root`, `--lock-alpha children` or `--lock-alpha all` with the rebuilt C fixture to test half-transparent premultiplied ARGB buffers. The default uses opaque XRGB buffers. The oracle composites the widgets in paint order and allows one channel level of rounding for blended child pixels. The lock-output-client example also accepts `paint NAME RGB X Y WIDTH HEIGHT PATCH_RGB` to change a rectangle on a uniform background and declare just that rectangle as damaged. A replacement attachment can trigger a full repair. Use `damage NAME X Y WIDTH HEIGHT` to damage the current attachment without replacing it. Send the original color as the patch color over the same rectangle to restore it.

### Retained damage for shared render elements

Build the placement fixture from the repository root. The first invocation requires a GLES-capable EGL device and a new output directory.

```sh
cargo build --offline --locked --profile preview --features settings-app --example profile-element-placements
target/preview/examples/profile-element-placements /tmp/strata-placement-images > placements.csv
target/preview/examples/profile-element-placements --bench > placement-timings.csv
```

The fixture draws three translucent placements of one element, moves and removes copies, clips a copy against the output edge and advances their content commits independently. It compares all four channels of the retained output with a forced full repaint at each step. It repeats the sequence with two rotating targets, deriving each target’s age from actual submissions. Both PNGs are saved even when the retained renderer skips a frame. The process exits unsuccessfully if any pixel differs.

The timing mode needs no EGL device. It measures elapsed time in the CPU damage tracker on settled scenes with one shared identity or one identity per placement. Each CSV row covers 256 damage evaluations after warm-up. For a build comparison, pin both processes to the same core and alternate the run order. Readback, image encoding and GLES execution are outside this benchmark.

### Heap allocations per completed client round

Pass `--heap-library` to the cadence profiler to bracket each sample with gperftools heap checkpoints. Use a build of libtcmalloc that exports HeapProfilerStart. The library is preloaded into the measured shell. The profiler takes the first checkpoint after the client warm-up and the second after the requested rounds or timed interval. Each sample in `samples.json` identifies its two heap files relative to the recording directory. A quiet sample ends before its resume probe.

```sh
python3 tools/profiling/profile-client-cadence.py --shell target/preview/strata-shell \
    --client "$build/overlap-client" --client-arg=--child-callbacks --client-arg=--opaque \
    --mode static --rounds 96 --heap-library libtcmalloc.so.4 \
    --no-frame-trace --output child-allocations
python3 tools/profile-ranks.py target/preview/strata-shell \
    child-allocations/heap/heap.0002.heap allocated --since child-allocations/heap/heap.0001.heap
```

Divide the interval’s total allocated bytes by the number of completed rounds. The live bytes in the second file describe allocations outstanding at that checkpoint. Use the same shell binary for symbol resolution and take separate runs without the heap profiler for CPU and PSS comparisons.

### Checking stacking across client windows

On a quiet 100% nested desktop, use the environment file printed by Strata and a host command that captures the entire output as a PNG. Build the existing damage-client and overlap-client fixtures first.

```sh
python3 tools/profiling/verify-window-stack.py --app-env "$app_environment" \
    --damage-client "$build/damage-client" --overlap-client "$build/overlap-client" \
    --output window-stack --capture "$capture_command"
```

The verifier maps a maximized window, a window with 144 subsurfaces and a floating foreground window. It removes the middle window, covers the others with a maximized window, uncovers them and finally closes every window. It checks the visible fixture colors at all eight checkpoints, compares the coverage before and after uncovering, and saves the full PNGs and pixel counts.

Use `python3 tools/profiling/report-client-cadence.py --heap RUN [RUN ...]` to summarize checkpointed recordings of the same workload and build. The report subtracts cumulative allocation counts and bytes within each sample and sums the deltas. It also reports the median live bytes at sample end and the median allocated bytes per completed client round across samples with a positive round count. An idle sample contributes its allocations and live heap. The reporter accepts raw gperftools checkpoint files and the same files archived individually with a `.zst` suffix. Use the stack-ranking command above to attribute those totals to code.

### Fragmented GLES draws and readback

The GLES batch fixture submits the same nonoverlapping regions individually and together. It compares the complete RGBA image and independently checks the painted area. The four draw paths are solid, textured, custom pixel shader and packed atlas. Cases include empty damage, exact batch boundaries, remainders, rotated output and a fractional texture crop.

```sh
cargo build --locked --profile preview --example profile-gles-batches
target/preview/examples/profile-gles-batches > pixels.csv
target/preview/examples/profile-gles-batches --bench > timing.csv
```

The default comparison requires an EGL device that supports instancing. It tests both rendering paths on that device. Use `--fallback-only` on a device without instancing. On Mesa, the following exercises an actual GLES 2 context and its client-memory readback. The optional half-float test requires an RGBA16F-renderable target with half-float readback support.

```sh
MESA_GLES_VERSION_OVERRIDE=2.0 MESA_EXTENSION_OVERRIDE=-GL_EXT_instanced_arrays \
    target/preview/examples/profile-gles-batches --fallback-only
target/preview/examples/profile-gles-batches --readback-fp16
```

Each timed sample submits 128 identical operations followed by one `glFinish`. Five samples per case follow a warm-up. Elapsed time includes submission and completion. Use separate runs to count GL calls so instrumentation stays outside timing samples. Set `LIBGL_ALWAYS_SOFTWARE=1 LP_NUM_THREADS=1` to select single-worker llvmpipe for comparisons.

### Independently paced native outputs

On a dedicated DRM test card with two or more active connectors, run the output profiler from a VT with DRM master available. It presents a different background on each connector and alternates a 48 × 32 pixel marker. Each worker owns its GLES context, damage history and scanout buffers. Each controller advances as soon as its previous page flip completes. Different active resolutions and refresh rates are supported.

```sh
mkdir -p measurements
STRATA_PROFILE_KMS_FRAMES="$PWD/measurements/flips" \
  target/preview/strata-shell --profile-kms-outputs /dev/dri/card0 DP-1 HDMI-A-1 --frames 120 \
  > measurements/outputs.json
python3 tools/profiling/kms_cadence.py measurements/flips.crtc-*
```

Trace files have a numeric CRTC suffix and must be new. The JSON summary associates connector names, dimensions and nominal modes with those controllers. It also records each worker’s first and last kernel timestamps and vblank sequence numbers. A single frame has no measurable rate. Run on VKMS with `--allow-software-rendering`; set `STRATA_PROFILE_KMS_GLES=1` to exercise the DMA-BUF scanout transfer on software GLES. The default software route reads back to the primary buffers. Normal completion, Ctrl+C and SIGTERM restore each worker’s saved plane state. The profiler drives native presentation directly. Starting a Wayland desktop with `--kms` still exposes one logical output or mirror group.

With `STRATA_PROFILE_KMS_GLES=1`, DMA-BUF export or import errors fail setup or reject a mode preview. This keeps forced-route timings attributable to DMA-BUF. In normal hardware sessions an incompatible pair of scanout slots can use GLES readback after a successful probe. The `transfer` column in each output's KMS CSV identifies the actual route for each flip, including transitions after a resolution change.

For a mixed-mode VKMS test, build the existing `capture-vkms-primary.c` reader and activate two controllers at different resolutions and refresh rates. The verifier saves each framebuffer, checks every pixel against its output’s marker and background, compares its kernel CRC, and replays damage, repair, cadence and restoration. Run it once for each transfer path.

```sh
python3 tools/profiling/verify-vkms-output-groups.py measurements/independent \
  --shell target/preview/strata-shell --card /dev/dri/card0 --debugfs /sys/kernel/debug/dri/0 \
  --reader ./capture-vkms-primary --connectors Virtual-2 Virtual-1 --transfer dmabuf
python3 tools/profiling/verify-vkms-output-groups.py measurements/independent --transfer dmabuf --recheck
```

During pixel verification the harness briefly stops both userspace workers and lets pending kernel flips settle. This keeps plane readback and CRC sampling on the same displayed image. Use the profiler directly for uninterrupted timing measurements.

### Two-output Wayland placement and input

In an isolated desktop test session with a writable runtime directory and session bus, run the integration test with the client protocol trace enabled.

```sh
WAYLAND_DEBUG=client cargo test --locked --profile preview --features settings-app --bin strata-shell \
  window_outputs::tests::xdg_fullscreen_maximize_and_popups_follow_their_output -- --exact --ignored --nocapture
```

The fixture advertises two outputs to a real Wayland client, with the 125% output above and to the left of the 100% output. It checks fullscreen retargeting and restoration, maximization, popup constraints, saved minimized placement, resize isolation and surface-local pointer and touch events. It exercises desktop dispatch in-process. Use the native output-group profiler separately to exercise independently scheduled scanout.

### Spanning-window GLES and callback replay

In a private Wayland test session with EGL and GLES, run the mixed-refresh desktop test. The optional output directory receives the full RGBA readbacks for independent inspection.

```sh
mkdir -p measurements/scene-outputs
STRATA_TEST_SCENE_IMAGES="$PWD/measurements/scene-outputs" WAYLAND_DEBUG=client \
  cargo test --locked --profile preview --features settings-app --bin strata-shell \
  window_outputs::tests::scenes::spanning_client_is_projected_and_presented_on_independent_outputs \
  -- --exact --ignored --nocapture
```

The fixture maps a real xdg-shell SHM client and popup onto 100% and 125% outputs with independent GLES contexts. Seven full-frame assertions cover a spanning window, movement after snapshot capture, an empty output, a window on one monitor and a popup crossing onto the other. The test checks frame callback resources, completion order, a live refresh change and an unmapped output. The CRTC-completion inputs in this test are injected. Run the VKMS mirror and independent-output fixtures to check kernel page-flip events.

### Exercising one lock across multiple outputs

Run the protocol tests in a private Wayland session with a session D-Bus. They use real ext-session-lock client resources, inject per-output render completions and check the order in which the locker receives configure, frame and locked events.

```sh
cargo test --locked --bin strata-shell session_lock::tests:: -- --ignored --test-threads=1
cargo build --locked --profile preview --example lock-output-client
```

The example client is a measurement fixture. The integration harness launches it through the compositor’s private locker socket, supplies a command FIFO in `STRATA_TEST_LOCK_COMMANDS`, and reads newline-delimited JSON from `STRATA_TEST_LOCK_EVENTS`. After the initial `ready` line, send `sync` to enumerate outputs by name. Send `lock`, then `map NAME` and `paint NAME f09320` to install an opaque test image. `retire NAME` destroys only the lock role. `remove NAME` tears down that surface. Finish with `unlock` and `quit`. Use this client only inside the test session.

The native acquisition in the output-lock evidence bundle maps two VKMS CRTCs to independent logical outputs using a test startup adapter. Replay the saved state dumps, per-output primary scanout images, kernel CRCs and restored configuration with Pillow installed.

```sh
python3 tools/profiling/verify-vkms-lock-outputs.py /path/to/evidence/native/results
```

### Replaying the interactive extended desktop

Use two active connectors on the same dedicated DRM card. Start the regular shell with `--kms CARD FIRST --extend SECOND --inspect`. Frame, GPU and output-queue trace paths use the requested filename for the primary and append `.1`, `.2` and so on for extended workers. The queue CSV identifies the logical monitor by connector name.

Build the SHM client using wayland-scanner and the xdg-shell protocol. Connect it to the Wayland socket printed by Strata. Each input line takes a monitor name and a six-digit RGB color. The client requests fullscreen on that monitor, paints the configured dimensions and reports the next frame callback. Two client processes can keep different colors active at once.

```sh
build=$(mktemp -d)
xml=$(pkg-config --variable=pkgdatadir wayland-protocols)/stable/xdg-shell/xdg-shell.xml
wayland-scanner client-header "$xml" "$build/xdg-shell.h"
wayland-scanner private-code "$xml" "$build/xdg-shell.c"
cc -O2 -I"$build" tools/profiling/extended-output-client.c "$build/xdg-shell.c" \
  $(pkg-config --cflags --libs wayland-client) -o "$build/extended-client"
WAYLAND_DISPLAY=wayland-1 "$build/extended-client"
```

The VKMS evidence includes separate readbacks of each primary plane, debugfs states, kernel CRCs, logical geometry and per-output traces. Recheck the saved acquisition with `python3 tools/profiling/verify-vkms-extended-session.py /path/to/results`.

### Inspect a live native monitor arrangement

Build the probe with `cargo build --profile preview --example native-arrangement`. In a native session, `target/preview/examples/native-arrangement` prints the Wayland position, logical size, physical mode and refresh rate of each active group. Passing a connector and logical X and Y stages that group at the requested coordinates. For example, placing an 800 × 600 secondary to the left of a 1024 × 768 primary with their lower edges aligned uses `native-arrangement Virtual-1 -800 168`. The probe and GTK editor use the same profile writer and wait for the server to advertise the new arrangement.

The two-output VKMS acquisition drives two fullscreen Wayland clients while changing placement and scale, captures each active primary plane and validates the image against the kernel CRC. It also drives the GTK position selector and Apply button on the guest Wayland socket. The offline verifier accepts both the original horizontal-session captures and captures containing the additional arrangement stages.

### Test native display modes

The native arrangement probe lists each logical output’s advertised modes. To test a particular size and refresh rate, run `target/preview/examples/native-arrangement preview CONNECTOR WIDTH HEIGHT REFRESH_MHZ` on the native Wayland socket. After the new mode appears, enter `keep` to persist it or `revert` to restore the previous configuration. If the process exits, the compositor's 20-second preview deadline still applies.

The VKMS mode fixture uses two independently active connectors, followed by a mirrored launch with two CRTCs. In the extended run it tests a refresh-only change, rejected and concurrent previews, a vanished client, GTK confirmation and placement, persistence, a failed settings write, client frame delivery under settings-lock contention, fullscreen pixels and restoration. The mirror run changes refresh while two primary and two overlay planes are active, then resizes the group over the GLES-to-DMA-BUF presentation path. Replay an archived run with `python3 tools/profiling/verify-vkms-modes.py shipping/results` and `python3 tools/profiling/verify-vkms-modes.py shipping-mirror/results --mirror`.


### Check mixed scales with GTK and VKMS

Build the GTK4 probe and run one instance per connector against the Wayland socket printed by the native compositor.

```sh
cc -O2 tools/profiling/observe-gtk-scale.c $(pkg-config --cflags --libs gtk4) -o /tmp/strata-gtk-scale
WAYLAND_DISPLAY=wayland-1 /tmp/strata-gtk-scale DP-1
```

With a connector argument the probe requests fullscreen on that monitor. Without an argument it opens a maximized window. It reports logical dimensions, the fractional GDK surface scale and the integer buffer scale, and draws a rectangle at fixed logical coordinates. The native scale evidence includes GTK reports, primary-plane images, kernel CRCs and logical placement. For the 160/120 case, the evidence also contains the submitted 800 × 600 GTK SHM pixels and a second nested calibration. The verifier compares each output with its own GTK source, including antialiasing at the surface edges. Replay with `python3 tools/profiling/verify-vkms-scales.py native/results` and `python3 tools/profiling/verify-vkms-scales.py mirror/results --mirror`.

### Fullscreen background on extended outputs

The extended-output SHM client accepts `CONNECTOR RRGGBB` to fill the configured size. Append `WIDTH HEIGHT ALPHA` to submit a fixed logical buffer size and a straight alpha value from 0 to 255. It premultiplies the submitted channels and prints the configured size after the frame callback. A client waiting for its next command keeps its old buffer through output scale changes.

Run `python3 tools/profiling/verify-vkms-fullscreen.py RESULTS` against a two-output fullscreen capture. It compares every primary-plane pixel against the expected centered client, black margins and unaffected neighboring desktop. It also verifies the CRTC checksum for each capture.

The SHM client also accepts `status`. It completes a Wayland round trip and prints the preferred integer buffer scale followed by the names of outputs its surface has entered. This command leaves the currently attached buffer in place. After recording those responses at the six fullscreen stages, run `python3 tools/profiling/verify-vkms-fullscreen.py RESULTS --membership` to check the client reports alongside the KMS captures.

### Scale preference dispatch

In an isolated Wayland test session, run the shell test binary with `--ignored --exact window_outputs::tests::membership::profile_scale_dispatch --nocapture`. The fixture measures an empty desktop, then maps 1, 16 and 64 real xdg toplevels, splits them across two logical monitors, and alternates the current implementation with a test-only copy of the preceding lookup loop. Seven rounds exercise both stable windows and the full notification pass used for scale edits. The `scale_dispatch` records contain window count, full-pass flag, revised-implementation flag, round and elapsed nanoseconds per refresh. Client creation, event-loop dispatch and GPU work take place outside the timed loop.

### Disconnect during a mode preview

Run `vkms-mode-disconnect.py` inside the disposable two-output VKMS guest with `/bin/strata-shell`, the `native-arrangement` example, the `set-mode` helper, and the writable test configuration. The extended run also uses `extended-client`, `read-primary`, Pillow and the two VKMS plane verification modules. The fixture toggles the configfs connector `dual/connectors/d0` mapped to `Virtual-1`. It saves the before/after DRM state, the Settings responses and the surviving output's verified scanout in `/tmp/results`.

Run each case in a fresh guest. Use no arguments for extended outputs, `--mirror` for a two-controller mirror, or `--baseline` with the previous binary to reproduce the stale confirmation. Each run checks the no-change preview, disconnect while a confirmation waits on the settings lock, and subsequent edits after reconnection.

### Kernel hotplug delivery to an open monitor editor

Run `vkms-hotplug.py` in the disposable two-output VKMS guest with the helper programs and plane oracles used by `vkms-mode-disconnect.py`. Install the current Strata Settings test binary as `/bin/settings-tests`. The fixture opens extended and mirrored sessions in turn. It measures the event worker's CPU runtime while idle and across eight connector transitions, plus the latency from a configfs change until the status file reflects it. The file reader checks at one-millisecond intervals.

The extended run holds the settings lock, starts an actual placement writer, unplugs its monitor and verifies that the saved configuration survives. A fullscreen client on the other output supplies a framebuffer and CRTC checksum comparison. Both runs unplug a connector during the native GTK confirmation dialog, observe the rollback and reconnect to the open editor. The results include raw statuses, thread timings, GTK logs and DRM state before startup and after shutdown.

### Window recovery on extended and mirrored outputs

Run `vkms-window-recovery.py` in the two-controller guest from the disconnect fixture. It uses the same helper programs, Python modules and writable VKMS configfs. Install `extended-client` as `/bin/extended-client`. Pass `--reference` with the earlier compositor installed as `/bin/reference-shell` to reproduce a fullscreen window remaining on the disconnected monitor.

The SHM client reports output membership and keeps displaying its 800 × 600 buffer during an unplug. The fixture reads the primary plane, compares every RGB pixel to the expected image and verifies the kernel CRTC checksum. It disconnects all outputs, reconnects the secondary first, exercises a fullscreen request naming a stale bound output, and checks the shell inspector after the primary disconnects. Reports contain elapsed client poll times and process CPU, RSS and PSS samples. CPU intervals include any compositor work between the observations. Raw reports, images, checksums and before/after DRM state are in `/tmp/results`.

### Render work while an output is disconnected

Run `vkms-offline-render.py` in the two-output guest described above with `extended-client`, `set-mode` and `read-primary`. Add `--reference` and install the preceding shell at `/bin/reference-shell` to compare both builds. The fixture transfers a fullscreen client from an unplugged secondary to the primary, repaints it six times, changes the color scheme through the settings file and reconnects the secondary. Per-output frame traces and renderer-thread CPU counters cover the same observation interval. RSS and PSS samples bracket the disconnect and the subsequent edits. The optional frame CSV column `worker_tid` identifies the thread that wrote each output trace. The fixture samples its Linux schedstat directly. Older builds still report whole-process CPU and per-output frame costs.

For the lock replay, run `vkms-offline-lock.py` in a fresh guest with the authenticated `lock-output-client` example installed as `swaylock`. The evidence bundle contains the test-only startup hook that calls `start_locker` and the guest init script. Copy the result directories out of each guest. Run `python3 tools/profiling/report-offline-render.py DESKTOP_RESULTS --lock LOCK_RESULTS` to verify the scanout images, CRTC checksums, frame intervals and DRM restoration.

The optional `vkms-offline-planes.py` replay uses the `client-buffer-sync --overlay-card` example on a single logical output. It unplugs the connector while the client's root and subsurface occupy two hardware planes, then reconnects it without another client commit. Pass `--planes PLANE_RESULTS/planes` to the report to verify the transitions, kernel checksums and primary/overlay plane counts.

### Measuring dispatch wakeups per output

In the two-controller VKMS guest, put `vkms-output-wakeups.py`, `eventfd_trace.py` and `vkms-mode-disconnect.py` together. The fixture requires `/bin/set-mode`, `/bin/strace` with descriptor decoding, and permission to trace the compositor. Install the previous build as `/bin/reference-shell` and the candidate as `/bin/strata-shell`. Run `python3 vkms-output-wakeups.py --reference` and copy the resulting `/tmp/results` directory out of the guest. The comparison waits for the blank or replacement desktop before sampling. It collects three untraced one-second intervals for each connector arrangement and then traces successful eventfd writes for 2.5 seconds.

In a fresh guest, run `vkms-parked-mode.py` with the `native-arrangement` example in `/bin`. It unplugs both monitors during an unconfirmed resolution change and reads the restored timing through Wayland while they are still disconnected. Save `/tmp/results/mode` beside the wakeup results. Run `python3 tools/profiling/report-output-wakeups.py RESULTS --mode MODE` on the host to recompute the syscall counts, compare controller timings and check shutdown restoration. CPU and context-switch estimates use the untraced intervals. The reported output signals exclude the session timer itself.

### Measuring the parked session timer

Use `--reference --dispatch-waits` with the two-output `vkms-output-wakeups.py` replay. Use the release with per-output wakeup suppression as the reference. Add `--interrupt` to exercise SIGINT on shutdown. The default is SIGTERM. The syscall trace includes completed epoll waits as well as eventfd writes. An epoll call still blocked when the tracer detaches does not count as a return. The guest collects PSS once per stage outside both the untraced CPU samples and the syscall trace.

Run `report-output-wakeups.py RESULTS --parked-service --mode MODE` on the host. It verifies that both builds stop signaling offline outputs and measures whether the dispatch thread continues returning from epoll with all connectors unplugged. The mode replay also applies and resets 125% fractional scaling on the unplugged secondary through the configuration reader. Logical sizing comes from xdg-output, and the kernel timing must stay fixed through both scale changes.

For a lock-owner replacement during blackout, run `vkms-offline-lock.py --parked-recovery` with the authenticated lock harness. It waits for both initial desktop submissions and both offline clears. The first locker then exits while the session stays locked. The replacement has to acquire the lock and paint on the offline controller before the test reconnects it. The guest saves the original and replacement lock framebuffers along with the kernel CRCs.

## Window title edits in an open switcher

Use the `replay/capture` driver in `strata-sprite-damage.tar.zst` to launch six GTK4 clients on nested Wayland. The driver selects the focused window through the shell inspector. The client changes its XDG toplevel title while the switcher stays open. The visual run records stable RGB captures, submitted frame IDs, the accessibility tree and GLES draws. It requires Weston 14 with development headers, Xvfb, ImageMagick, Pillow, GTK4 with PyGObject and the icon and font assets used by the shell. Each invocation needs an empty results directory.

```sh
export STRATA_PROFILE_RASTER_SWITCHER_ICONS=0
bash replay/capture "$old_shell" baseline-125 1.25 atlas visual
bash replay/capture "$new_shell" revised-125 1.25 atlas visual
STRATA_PROFILE_FULL_COMPOSITION=1 bash replay/capture "$new_shell" full-125 1.25 atlas visual
python3 tools/profiling/verify-switcher-caption-damage.py baseline-125 revised-125 full-125
```

Run `rejected visual` in place of `atlas visual` to exercise atlas shader fallback. Use `atlas timing` to sample 30 title changes without tracing GLES calls, and exclude the first change when comparing repeated digit replacements. Per-process and dispatch-thread CPU cover the interval from requesting each change until observing its submitted frame. PSS includes shared pages in proportion to their mappings.

## Semantic updates and unchanged shell frames

The replay in `strata-unchanged-scene.tar.zst` changes the titles of two real GTK4 windows while the keyboard switcher stays open. Each capture records the focused cell, the unselected cell, the full host image, and the frame and component trace intervals surrounding the change. With `STRATA_TEST_ATSPI=1`, the replay also queries the live accessibility tree on the application's private bus. It requires the Atspi 2.0 typelib and the AT-SPI registry.

```sh
export STRATA_PROFILE_RASTER_SWITCHER_ICONS=0
STRATA_TEST_ATSPI=1 bash replay/capture "$shell" after 1.25 atlas visual
STRATA_PROFILE_FULL_COMPOSITION=1 bash replay/capture "$shell" full 1.25 atlas visual
python3 tools/profiling/verify-semantic-repaint.py after full
```

The verifier decodes all eleven images, compares them to the reference, and checks that an invisible title update updates its semantic name without allocating a raster or submitting a frame. Editing the selected title to use extra spaces exercises the render worker's independent comparison. The title still passes through normal layout. For a CPU and PSS trace, select `timing` in place of `visual`. The sampler uses fixed intervals so a skipped submission counts as a measured result.

## Grouped window captions and live thumbnails

The `strata-group-labels.tar.zst` fixture opens six GTK4 applications, including one with nine windows and one without a desktop-file entry. The keyboard switcher displays a page of live thumbnails. Applications change their XDG titles and GTK surfaces while the switcher stays open. The replay navigates to a later member page, collapses and reopens it, then closes the switcher.

```sh
export STRATA_PROFILE_RASTER_SWITCHER_ICONS=0
STRATA_TEST_ATSPI=1 bash replay/capture "$shell" after 1.25 atlas visual
STRATA_PROFILE_FULL_COMPOSITION=1 bash replay/capture "$shell" full 1.25 atlas visual
python3 tools/profiling/verify-semantic-repaint.py --grouped after full
```

The verifier checks image dimensions, decoded RGB, later exposure of titles edited off-page, AT-SPI cell names and focus when recorded, and the frame and component work associated with each edit. The `fallback-replay` variant removes the nine-window application's desktop entry too. Its first window then supplies both the application caption and an expanded preview caption. The timing driver samples fixed observation intervals and checks each GTK title acknowledgement. See the archive for the run order and launch environment.

### Attributing CPU during a cadence run

Use the CPU report on recordings of the same workload and executable.

```sh
python3 tools/profiling/report-client-cadence.py --cpu run-a run-b run-c
```

The recorder measures the shell process with its POSIX CPU clock. A short-lived thread contributes even if it starts and exits inside the interval. Linux schedstat separately supplies CPU runtime, runnable queue wait and scheduling slices for threads present at both snapshots. The recorder pairs the TID with the task start time to distinguish reused IDs and groups matching kernel thread names. Thread names can be truncated. Runnable wait measures time ready for a CPU and depends on kernel scheduler accounting.

The report lists the ten busiest observed groups or all active groups if fewer ran. Each rate divides the total time for that group by the total measured duration. The median and p95 use individual interval rates. The median entries identify both contributing intervals for even sample counts. The peak entry identifies its run and sample, so the thread breakdown can be checked against the corresponding frame range. For historical recordings the process result is unavailable. The observed-thread report still works. When recordings have different capabilities, each CPU distribution gives its own sample count. Thread and process checkpoints are sampled in sequence, so their attributed totals can differ slightly even with a stable set of threads.


To break a large owner down by renderer dependency, copy its exact name from the owner ranking. For example, this reports live bytes assigned to render-worker initialization by the deepest Smithay function on each stack.

```sh
python3 tools/profile-ranks.py target/preview/strata-shell run/heap.0002.heap live \
  --owner '<strata_shell::render_thread::Render>::new' --callee-prefix 'smithay::'
```

Each sample belongs to one row. The unmatched row includes direct allocations and paths without a matching callee. Percentages use the selected owner's weight. The same option works with CPU samples and interval allocation bytes.

### Overview caption and client damage

Build the SHM damage client as above and build the compositor with Vulkan enabled. Use Weston 15 with its kiosk shell, development headers, headless GL backend and weston-screenshooter. Python 3 needs Pillow. Run from the repository root with a fresh results directory for each scale.

```sh
cargo build --locked --features vulkan --bin strata-shell
for scale in 1 1.25 1.75; do
    tools/profiling/run-picker-damage.sh target/debug/strata-shell "$build/damage-client" "$build/picker-$scale" "$scale"
done
```

The wrapper starts a private Weston keyboard and debug screenshot interface in a temporary runtime directory. It maps F8 to overview and uses Tab to expose the selected title. The client accepts a lowercase `t` followed by a newline-terminated title, commits the metadata without attaching or damaging a buffer and acknowledges the round trip. A bare newline paints a client update. Use `p` followed by a newline-terminated title to change the title and paint in one surface commit.

Each run saves the host PNGs, frame CSVs and logs for ordinary and forced full composition. The verifier requires new overview submissions at the requested scale, smaller stage redraws for stable geometry, exact restoration of the long title, separate client and caption changes, and full-output RGB equality between the two runs. Stage area measures composition work. Swapchain image repair may cover more pixels.

With the picker still open, a second floating client maps with a dark green background. Both clients then receive paint commands before the verifier waits for either reply. One changes its title in the same commit. The verifier checks the orange and green pixel counts, restores the selected title without changing either preview and closes the second client. It requires a full composition on insertion and removal, and checks that the second background is gone. The two processes may submit in separate frames. The trace records the actual submissions.
