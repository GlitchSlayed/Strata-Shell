# Strata CPU and memory profile

The workload started a release compositor in its calendar view, then used its normal keyboard input path to open and dismiss Quick Settings and the app grid, including keyboard navigation. It ran at 1920 × 1080 with 150% scale, Yaru icons, Gaussian blur, and animations enabled. Weston ran nested with llvmpipe (four workers), Xvfb and a private D-Bus session. Results describe this workload on this machine.

| Measurement | Before | After | Change |
| --- | ---: | ---: | ---: |
| Process CPU seconds | 10.65 | 8.55 | -19.7% |
| Peak RSS, MiB | 330.27 | 235.27 | -28.8% |
| Ending PSS, MiB | 304.24 | 193.49 | -36.4% |
| Ending private pages, MiB | 279.42 | 168.73 | -39.6% |
| Ending live heap, MiB | 279.02 | 132.33 | -52.6% |
| Total allocation traffic, MiB | 485.50 | 373.29 | -23.1% |

The first four rows give the medians of three **unprofiled** process runs per build. The final two rows come from the third heap checkpoint of one instrumented run per build. Peak RSS is the largest observed 200 ms sample. PSS apportions shared pages across processes. OS memory includes allocator overhead, mappings and CPU-side driver allocations. GPU VRAM and other processes are outside these measurements.

## Ten largest CPU and live-heap owners before optimization

Each sample or allocation is charged once, to its closest Strata stack frame. When there is no Strata frame, the leaf symbol or module receives it. Anonymous executable mappings include JIT-generated code. The recorded image lacks names for individual JIT routines. Compiler-generated closures are grouped with their function. Percentages are shares within a recording, so a component can grow in percentage even when it consumes fewer resources.

| Rank | CPU owner | Before samples (%) | After samples | Live heap owner | Before MiB | After MiB |
| ---: | --- | ---: | ---: | --- | ---: | ---: |
| 1 | anonymous / JIT code | 432 (48.3%) | 495 | pipeline_gpu.Programs.new | 96.21 | 0.00 |
| 2 | icon_theme.file | 105 (11.7%) | 10 | render_thread.Render.new | 42.91 | 42.91 |
| 3 | theme.raster_round | 67 (7.5%) | 8 | effects.Blur.new | 33.58 | 27.55 |
| 4 | wallpaper.Wallpapers.new | 46 (5.1%) | 3 | wallpaper.Wallpapers.new | 18.02 | 9.01 |
| 5 | libm.so.6 | 39 (4.4%) | 40 | scene_motion.Stage.draw | 16.45 | 16.83 |
| 6 | render_thread.Render.draw_desktop | 23 (2.6%) | 32 | scene_motion.Stage.prepare | 15.82 | 15.82 |
| 7 | pipeline_gpu.Programs.new | 20 (2.2%) | 0 | kawase.Kawase.new | 13.47 | 0.00 |
| 8 | render_thread.Render.new | 20 (2.2%) | 6 | effects.Blur.update | 7.93 | 8.08 |
| 9 | Mesa Gallium | 14 (1.6%) | 21 | render_thread.Render.draw_desktop | 7.91 | 0.35 |
| 10 | directory_watch.DirectoryWatch.register | 13 (1.5%) | 1 | shell.Shell.buffer | 7.91 | 0.00 |


A zero for a former owner means that symbol received no samples or allocations in the later recording. Moving an allocation to another call site can change its attribution. The process totals above capture the net effect.

## Changes driven by the traces

- **Effect shaders and tiling.** Each custom effect shader compiles at first use in its GLES context. Gaussian-only sessions avoid compiling the Dual Kawase programs, tile preview and weather shaders until those features are used. First use of a new effect still pays its shader compilation cost.
- **Wallpaper and compositor startup.** Strata decodes and uploads the active light or dark wallpaper on demand. Switching styles replaces the texture. EGL, Wayland and the driver still perform their own initialization.
- **Shell painting and upload.** Panel-only frames allocate a panel-height raster. Completed overlays transfer their pixel allocation to the render thread. Rounded rectangles use a scanline fill for covered interiors while preserving antialiased corner and stroke calculations. Font loading references the bundled bytes directly.
- **GLES passes.** Gaussian blur without additional stages processes the union of its visible consumers. The horizontal pass includes a halo large enough for every vertical tap. The full-output path remains available for overview and effect pipelines. Animation drawing identifies opaque scene copies and releases its outgoing texture when a transition completes. Driver and JIT costs are measured through the workload as a whole.
- **Theme lookup.** The icon resolver precomputes the installed directories for each theme. Watched paths still invalidate the lookup after an icon pack changes. This reduces repeated filesystem probes across missing theme roots.

## Sampling and reproducibility

Both binaries used the same Rust compiler, release settings and line tables. CPU samples used gperftools with thread CPU clocks at 100 Hz. The opt-in profiling launcher registers native pthreads and unblocks its reserved SIGPROF in each worker. This includes Mesa-created threads. Kernel CPU accounting provides an independent check. The native tests alternated build order and used identical timed input. Startup and a 13-second post-readiness workload are included. Linux reported a four-core cgroup CPU quota.

| Native run | Before CPU s | After CPU s | Before peak RSS MiB | After peak RSS MiB |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 9.70 | 7.84 | 330.3 | 235.3 |
| 2 | 10.65 | 8.55 | 330.4 | 227.7 |
| 3 | 10.67 | 9.23 | 322.5 | 235.4 |

The before CPU capture recorded 895 samples over 9.24 process CPU-seconds.

The final CPU capture recorded 685 samples over 6.94 process CPU-seconds.

At 1920 × 1080 and 150% scale, a panel-only Gaussian blur at radius 8 paints 50 output rows and up to 59 intermediate rows instead of 1,080 rows in both passes. Visible panels and dialogs still expand the filtered area when they share a pipeline.

In the before/after screenshot comparison the app grid matched pixel for pixel. The maximum absolute channel difference in Quick Settings and the calendar was one on an 8-bit scale. A nested test with a real Wayland client also verified independent panel and calendar effect colors after live reconfiguration.

Anonymous/JIT code remains the largest CPU group. Its sample count increased in the optimized capture. The combined unprofiled process CPU cost fell. These measurements do not isolate the impact of each individual source change or establish a hardware-GPU speedup.

The evidence ZIP contains CPU traces, heap snapshots, full rankings by CPU, outstanding bytes and allocated bytes, and process and thread counters. The profiler guide in the source tree includes the replay input and build instructions. Physical GPU memory, latency, power use, and sustained behavior under real client workloads remain unmeasured.
