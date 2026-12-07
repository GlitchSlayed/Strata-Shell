# Strata rendering profile, 2 December 2026

The nested release shell exercised the calendar, Quick Settings, app grid, overview and keyboard navigation at 1920 × 1080 and 150% scale. Median process CPU fell from 9.52 to 7.56 seconds. The slowest frame in each run fell from a median of 483 to 192 ms. Typical frames still exceeded the 16.7 ms budget on llvmpipe.

## Measurements

| Metric | Baseline | Blur and popup changes | With scheduler and retained layouts |
|---|---:|---:|---:|
| Process CPU seconds | 9.52 | 7.49 | 7.56 |
| Peak sampled RSS, MiB | 271.80 | 274.76 | 269.66 |
| Ending PSS, MiB | 243.79 | 246.74 | 235.85 |
| Submitted frames | 84.00 | 82.00 | 90.00 |
| P50 frame, ms | 59.12 | 61.88 | 62.27 |
| P95 frame, ms | 98.90 | 122.89 | 98.34 |
| Slowest frame, ms | 483.43 | 213.97 | 191.53 |
| Ending live heap, MiB | 147.64 | 148.15 | 148.09 |
| Cumulative allocations, MiB | 521.99 | 532.99 | 531.27 |

Process and frame metrics are medians of three native runs per build. P95 uses the nearest rank within each run. Each heap result comes from a separate instrumented run. Startup is included. Input begins when the nested Wayland socket is ready and follows the 13-second repository replay. Background services and CPU scheduling vary across runs. The first two builds alternated across the native series. The final three runs followed the scheduler change. CPU samples use gperftools at 100 Hz. The host is Weston on Xvfb, with Mesa llvmpipe, four renderer workers and a four-core cgroup quota. Measurements cover Strata’s PID.

## Decisions

| Candidate | Benefit | Cost or constraint | Decision |
|---|---|---|---|
| Combine Gaussian samples | Up to 13 texture fetches per axis for the original 25-tap filter | Pairing requires linear sampling and a radius up to 12 physical pixels. A second program is needed for larger kernels. | Keep both kernels and compile each on first use. |
| Bound popup allocations | Fewer blank pixels to allocate, upload and composite | Bounds must include the notification island, focus and any overlaid surfaces. | Crop the Quick Settings and calendar buffers. Keep full-size layers for overview and other overlapping content. |
| Poll less frequently | Avoid rebuilding unchanged snapshots and waking the renderer at the display rate | Service-only updates can wait up to the 100 ms maintenance interval. Capture needs its own cadence. | Wake on input and client commits, retry when the queue drains, and keep bounded maintenance polling. |
| Clip blur by client damage | Skip unrelated regions and reduce sampling | Custom filters and layered backdrops can read beyond local damage. | Clip cached Gaussian updates for raw scene input and preserve the full fallback. |
| Disable buffering or lower resolution globally | May reduce memory or work | Changes presentation or sharpness for every session. The heap trace does not isolate a benefit. | Preserve the existing defaults. |

The final P50 regressed by 3.1 ms. The CPU reduction and shorter worst frame did not eliminate missed deadlines. Live heap and allocation traffic also did not improve. The evidence includes native timings, per-thread scheduling data, phase traces, CPU stacks and all three heap checkpoints for each build.

## Ten largest CPU and heap owners in the final recording

Each CPU sample or live allocation is assigned to its closest Strata stack frame. Anonymous mappings include driver JIT code. Percentages within a single recording do not establish which shader caused a sample.

| Rank | CPU owner | Samples | CPU share | Live heap owner | Live MiB |
|---:|---|---:|---:|---|---:|
| 1 | anonymous / JIT code | 599 | 79.87% | render_thread::Render::new | 42.93 |
| 2 | libgallium-25.0.7-2+deb13u1.so | 34 | 4.53% | scene_motion::Stage::draw | 16.23 |
| 3 | render_thread::Render::draw_desktop | 32 | 4.27% | effects::Blur::new | 15.83 |
| 4 | theme::raster_round | 16 | 2.13% | render_thread::Render::draw_desktop | 15.82 |
| 5 | scene_motion::Stage::prepare | 7 | 0.93% | scene_motion::Stage::prepare | 15.82 |
| 6 | render_thread::Render::new | 6 | 0.80% | effects::Blur::update | 14.33 |
| 7 | icon_theme::file | 5 | 0.67% | wallpaper::Wallpapers::new | 9.01 |
| 8 | app_session::Session::start | 5 | 0.67% | output_scale::Raster::new | 7.91 |
| 9 | libc.so.6 | 4 | 0.53% | effects::rounded_program | 5.83 |
| 10 | wallpaper::Wallpapers::new | 4 | 0.53% | effects::SceneElement as RenderElementGlesRenderer::draw | 1.14 |

## Frame stages and idle behavior

The profiler records evaluated and submitted frames, distinguishes dispatch requests from autonomous animation ticks, and times scene update, composition, output drawing and host submission. Percentiles and over-budget counts are grouped by scene and origin. Thread traces include runnable wait time and scheduling slices. Host submission can block on the driver. These durations do not measure GPU completion or input-to-display latency.

- Before the scheduler change, the ten-second idle run recorded 574 evaluations and 1 host submission. Strata used 0.26 CPU seconds after the first two seconds.
- After the scheduler change, the ten-second idle run recorded 1 evaluations and 1 host submission. Strata used 0.08 CPU seconds after the first two seconds.

The release animation test suspended the dispatch thread during a Quick Settings transition. The render thread submitted six frames during a 500 ms observation inside that stall.

| Final active run (stack-2) | Submitted frames | P50 scene update, ms | P50 composition, ms | P50 output, ms | P50 host submit, ms | Frames over budget |
|---|---:|---:|---:|---:|---:|---:|
| dispatch/calendar | 3 | 0.10 | 4.46 | 14.87 | 13.79 | 3 |
| dispatch/desktop | 5 | 0.06 | 1.87 | 11.04 | 9.40 | 4 |
| animation/desktop | 14 | 0.05 | 0.00 | 0.21 | 63.31 | 14 |
| dispatch/quick-settings | 14 | 0.06 | 0.00 | 11.82 | 56.89 | 14 |
| animation/quick-settings | 8 | 0.05 | 0.00 | 0.24 | 58.49 | 8 |
| dispatch/apps | 19 | 0.06 | 0.00 | 0.25 | 61.41 | 19 |
| animation/apps | 11 | 0.06 | 0.00 | 0.22 | 62.00 | 11 |
| dispatch/overview | 12 | 0.06 | 0.00 | 6.81 | 58.94 | 12 |
| animation/overview | 4 | 0.05 | 0.00 | 6.87 | 61.20 | 4 |

## Image checks

The release binaries opened each view directly. The pixel comparison masks the panel clock, which changed between captures. Every other pixel is included.

| View | Scale | Maximum channel difference (0–255) | Pixels differing by more than 3 |
|---|---:|---:|---:|
| quick | 100% | 1 | 0 |
| calendar | 100% | 1 | 0 |
| grid | 100% | 1 | 0 |
| quick | 150% | 1 | 0 |
| calendar | 150% | 1 | 0 |
| grid | 150% | 1 | 0 |

A maximized native Wayland test client committed two 60 × 60 pixel damage rectangles. The first changed a region outside Quick Settings. The second changed pixels behind its translucent Gaussian backdrop. For all three states, the damage-limited path matched the full-filter control pixel for pixel below the live panel. Against the original 25-sample shader, the saturated edge differed by up to 8 levels in an 8-bit channel.

The environment exposes no DRM device. Physical scanout, plane selection, hardware VRAM, mixed-monitor pacing and power draw remain unmeasured. [Rendering goals and implementation status](RENDERING.md)

## Indicator damage replay

A second release replay sent three brightness changes to a private backlight fixture at 1600 × 900 and 125% scale. Each change exercises the shared on-screen indicator used for brightness, output volume and microphone level. Each run includes startup and 8.5 seconds after Wayland readiness. Each timing below is the median of three runs per build.

| Measurement | Full-output baseline | Damage-limited output |
|---|---:|---:|
| Process CPU seconds | 1.62 | 1.18 |
| Peak sampled RSS, MiB | 162.00 | 160.46 |
| Autonomous indicator frames per run | 13.00 | 20.00 |
| P50 autonomous frame, ms | 45.62 | 10.00 |
| P95 autonomous frame, ms | 133.61 | 59.91 |
| P50 output-draw stage, ms | 0.24 | 0.25 |

The indicator requested damage to 21,210 pixels per autonomous frame (1.47% of the output). EGL buffer age allowed the renderer to repair that same area throughout these autonomous frames. Unknown age, a changed scene, and output-wide effects retain a full-repair path. Idle, visible and dismissed release screenshots matched the full-output baseline pixel for pixel outside the live panel clock. The test used nested Weston and llvmpipe.

## Compiler profiles

Use `cargo run --profile preview` for optimized edit/build cycles. The preview profile enables incremental compilation for Strata and uses optimization level 2 for both the shell and Settings. It inherits Cargo's release settings for dependencies. Distribution builds continue to use the portable release profile at level 3.

| Measured on rustc 1.100.1, four-core quota | Release, level 3 | Release, Strata at level 2 | Preview |
|---|---:|---:|---:|
| Warm rebuild after touching the shell entry point, seconds | 61.77 | 53.31 | 4.35 |
| Process CPU, seconds | 8.59 | 7.80 | 7.67 |
| Submitted frames | 85 | 84 | 82 |
| P50 submitted frame, ms | 62.29 | 63.88 | 66.40 |
| P95 submitted frame, ms | 121.82 | 120.48 | 102.41 |
| Peak sampled RSS, MiB | 276.77 | 277.84 | 276.61 |

Each warm build time is one observation. The two release comparison binaries had the same line-table debug setting. Preview used its shipping profile definition, including its default debug setting. Building the shell in an empty preview target took 3 minutes 51 seconds and populated about 1.1 GiB of build artifacts. After a one-line help-text edit, a warm preview rebuild took 3.73 seconds. The edited executable printed the new text. Reverting the edit and rebuilding restored the original output.

Runtime figures are medians of three 13-second nested Weston replays per configuration at 1920 × 1080 and 150% scale on llvmpipe. The first two configurations alternated. The preview runs followed. Every run exercised the calendar, desktop, Quick Settings, applications and overview. Preview shortened the edit/build cycle. Its median frame took longer and its tail varied substantially across runs, so these results support a development profile without establishing a shipping frame-rate improvement. Reproduction instructions are in `tools/profiling/README.md`.

Quick Settings, calendar and app-grid captures from preview and release matched pixel for pixel at 150% scale outside a 300 × 48 physical-pixel mask over the live panel clock. These are software-rendered results. Hardware timing requires a separate run.

## Shared GLES image uploads

The panel image replay replaces a solid-color effect with a 512 × 512 RGBA texture. The shell first presents the changed configuration, then presents the decoded image. Each four-second trial ran the optimized preview compositor on nested Weston and llvmpipe at 1280 × 720, 150% scale, with four Mesa workers. Three trials per binary ran in alternating pairs. Each trial submitted three frames including startup.

| Median across three runs | Render-thread upload | Shared-context worker |
|---|---:|---:|
| Time between configuration and image submissions, ms | 117.61 | 67.19 |
| Image frame render time, ms | 78.14 | 66.97 |
| Process CPU, seconds | 0.89 | 0.86 |
| Peak sampled RSS, MiB | 153.53 | 166.54 |

The worker completed its writes before waking the retained renderer in all three runs. The submission interval includes decode, scheduling and composition. It does not isolate transfer time or physical display latency. The earlier implementation waited for another dispatch opportunity. Individual baseline intervals ranged from 107 to 309 ms. The shared-context path ranged from 60 to 72 ms. Its median peak RSS grew by 13 MiB. The additional EGL context is created only when an image stage requests an asset.

The 512-pixel panel fixture repeated every 48 physical pixels as expected. Comparing the first pair of captured desktops found zero pixel differences outside the live clock. A separate GLES readback compared every RGBA byte for a nonuniform translucent pattern on the shared and local upload paths. These measurements cover software GLES. Physical GPU memory, transfer concurrency and scanout timing remain unmeasured.

## Output reconfiguration and shader reuse

Six changes to Quick Settings output scale cycled through 125%, 150% and 100% twice at a fixed 1280 × 720. Each build ran three 12-second nested Weston trials on llvmpipe with four Mesa workers. The table uses the median of each build's three run summaries. CPU and RSS include startup. Frame times exclude the initial presentation and include every subsequent submitted frame.

| Metric | Recreated effect renderer | Retained GLES programs |
|---|---:|---:|
| Process CPU, seconds | 2.84 | 2.69 |
| Peak sampled RSS, MiB | 194.33 | 181.20 |
| Subsequent submitted frames | 12 | 12 |
| P50 submitted frame, ms | 49.94 | 41.60 |
| P95 submitted frame, ms | 121.12 | 95.33 |
| GLES program links in a separate instrumented run | 133 | 25 |
| 1280 × 720 texture image definitions in that run | 36 | 24 |

The instrumented replay counted calls to `glLinkProgram` and full-size `glTexImage2D` through EGL's procedure lookup, including startup. Frame timings came from separate runs with the instrumentation disabled. The two permanent targets save 12 full-size texture definitions across the six scale changes. Resizing the physical framebuffer allocates a new target pair and invalidates the Kawase pyramid. Both types of change discard size-dependent backdrop, tiling and damage state.

At each of the three scales, the captured reference and optimized frames matched pixel for pixel outside the live panel clock. These results measure nested software rendering.

A second replay changed the nested window resolution through 1001 × 637, 920 × 580 and 1280 × 720. Each build submitted the matching framebuffer pixel counts (637637, 533600 and 921600). All three screenshot comparisons differed only in the panel clock.

## Host refresh changes in a nested session

A Weston test module announced 144000, 59940, zero and 120000 millihertz on the hosting output. A long-lived Wayland client observed Strata's mode changes, and a fresh client enumerated modes after each step. Every fresh client saw one current and preferred mode. At the unknown rate Strata retained 59940 millihertz, including when the nested window resized from 1280 × 720 to 1001 × 637. The final mode reported 120000 millihertz at the new dimensions. The render-thread frame trace followed the announced rates. This exercises protocol propagation and scheduler input on one nested output. It does not measure physical presentation at those rates.

## Damage from native Wayland clients

A maximized SHM client alternated 40 commits between two 60 × 60 buffer-pixel squares. The left square was outside Quick Settings and the right square was behind its Gaussian backdrop. The nested output was 1920 × 1080 at 150% scale. Each build ran three 12-second Weston/llvmpipe trials with four Mesa workers. The table shows the median of the run summaries. Frame and area statistics cover the 40 commits. CPU and peak RSS cover the entire compositor process run, including startup.

| Metric | Full composition and presentation | Retained composition and partial presentation |
|---|---:|---:|
| Submitted frames in the commit interval | 40 | 40 |
| P50 frame time, ms | 28.69 | 5.57 |
| P95 frame time, ms | 50.95 | 10.60 |
| Median retained composition, ms | 11.14 | 0.86 |
| Total host damage, physical pixels | 82,944,000 | 442,840 |
| Total backbuffer repair, physical pixels | 82,944,000 | 442,840 |
| Process CPU, seconds | 6.02 | 2.15 |
| Peak sampled RSS, MiB | 205.02 | 205.26 |

The unfiltered update covered 8,100 physical pixels after scaling. The update under the popup covered 14,042 pixels including the affected blur footprint. The retained composition uses a GLES scissor when repainting the same stage texture. If the stage rotates to a spare target, it paints that entire target. EGL buffer age separately determines how much of the output backbuffer to repair. In these runs the backbuffer repair area equaled the submitted damage.

At 150% scale all 12 pairs of captures (initial, first change, second change and final in each trial) matched exactly outside the panel clock. Hardware GPU time, bandwidth and power were not measured.

A separate 1280 × 720 desktop replay at 100% scale submitted 3,600 pixels per commit and matched all four reference screenshots outside the clock. Its P50 frame time changed from 9.54 to 2.67 ms. P95 changed from 14.31 to 14.63 ms in that single pair.

Adding a custom Color stage to the Quick Settings filter exercised the full-output fallback. Every submitted frame covered 921,600 pixels and all three fallback captures matched the previous build outside the clock.

## Simultaneous damage in distant regions

A single maximized Wayland client toggled two 60 × 60 squares in the same surface commit. One square was under a translucent Quick Settings popup and one was on the exposed desktop. The replay used a 1920 × 1080 nested output at 150%, an eight-logical-pixel Gaussian radius, Weston and llvmpipe with four Mesa workers. Each trial sent 40 commits. The following values are medians of three 12-second trials per build. Frame times and damage cover the commit interval. Process CPU and peak sampled RSS include startup.

| Metric | Enclosing rectangle | Sparse regions |
|---|---:|---:|
| Host damage per two-square update, physical pixels | 606,730 | 22,142 |
| Host damage over the interval, physical pixels | 24,269,200 | 885,680 |
| Backbuffer repair over the interval, physical pixels | 24,269,200 | 885,680 |
| Median retained composition, ms | 9.84 | 1.50 |
| P50 frame time, ms | 25.59 | 6.79 |
| P95 frame time, ms | 44.71 | 29.29 |
| Process CPU, seconds | 5.85 | 2.27 |
| Peak sampled RSS, MiB | 207.59 | 205.49 |

One reference trial included an additional full-output submission during the measurement window. The raw traces include that frame. P95 varied from 8.75 to 31.52 ms across the new trials. These timings measure CPU wall time through host submission. Physical GPU execution time, bandwidth and power remain unmeasured.

Limiting only backbuffer repair and host damage to the separate rectangles reduced the reported area to 22,142 pixels, but kept the P50 frame time at 25.07 ms in one intermediate trial. The retained stage was still painting the intervening area. The final implementation clips both Gaussian passes and the retained composition. Replaying the layer stack adds draw calls, so the stage uses multiple scissors only for two or three regions with at least a fourfold reduction in covered area. Gaussian passes and the final output copy submit multiple rectangles in one texture draw per pass.

At 1280 × 720 and 100% scale on the exposed desktop, P50 changed from 3.81 to 2.65 ms. The composition stage alone took 0.62 ms versus 0.31 ms, illustrating the cost of replaying inexpensive layers. At 150% with both squares underneath Quick Settings, P50 changed from 10.42 to 8.06 ms and P95 increased from 18.34 to 23.30 ms in one pair of runs.

All 20 reference/optimized capture pairs matched outside the ticking panel clock. The checks covered initial placement, both squares visible, both cleared and the final frame. The unit tests additionally cycle through simulated swapchains of one to five buffers and verify every reconstructed pixel after indicator movement and dismissal.

## GLES timestamps and recorder overhead

The native recorder sampled a 1920 × 1080 nested desktop at 150% scale. Each trial updated two distant patches in a Wayland client 40 times while Quick Settings was open. One patch was underneath an eight-logical-pixel Gaussian backdrop. Three CPU-frame-only trials alternated with three trials using presentation-context timestamps on llvmpipe. The table gives the median of each set of run summaries.

| Metric | CPU frame trace | CPU and GLES traces |
|---|---:|---:|
| CPU wall time through host submission, P50 ms | 6.93 | 7.84 |
| CPU wall time through host submission, P95 ms | 19.37 | 20.88 |
| Process CPU time over 12 seconds, s | 2.09 | 2.51 |
| Peak sampled RSS, MiB | 205.50 | 206.29 |

The GLES command-stream interval had a P50 of 5.61 ms and P95 of 16.94 ms. The independently calculated stage medians were 2.03 ms for scene and blur, 1.43 ms for retained composition, and 1.97 ms for output drawing. The 121 submissions during the three commit intervals all produced valid samples. One interval included an additional full-output submission. Across the entire three recordings, all 150 submissions produced valid timestamps.

The instrumented trials added 0.91 ms to median CPU frame time on this workload. Timer commands, driver handling and result collection all affect the recording. These nanosecond timestamps include elapsed time between commands on the software renderer. Physical GPU timing, presentation latency and energy use require hardware measurements.

With the timer extension hidden, the same workload continued to render and produced a CPU frame summary and explicit unsupported status. All 16 capture pairs across the four comparisons matched outside the live panel clock. Tests cover a full query pool, clock discontinuity, non-monotonic timestamps, out-of-order results and an interrupted final CSV row.

## Sparse updates with Night Light and software dimming

A maximized native Wayland client toggled two distant 60 × 60 buffer-pixel squares per commit, one behind Quick Settings. The nested output used 1920 × 1080 at 150% scale, Night Light at 3000 K and an eight-logical-pixel Gaussian backdrop. Weston hosted the session, and llvmpipe used four rendering workers. Each trial lasted 12 seconds with a 40-commit measurement interval. Each table entry is the median of three run summaries per build.

| Metric | Full-output correction | Correction of repaired regions |
|---|---:|---:|
| CPU frame time through submission, P50 ms (CPU trace only) | 30.68 | 7.19 |
| CPU frame time through submission, P95 ms (CPU trace only) | 38.04 | 15.90 |
| Process CPU time, s (CPU trace only) | 6.28 | 2.39 |
| Peak sampled RSS, MiB (CPU trace only) | 205.74 | 205.65 |
| GLES command-stream time, P50 ms (timer enabled) | 28.16 | 5.60 |
| GLES output-drawing interval, P50 ms (timer enabled) | 11.81 | 1.88 |
| Host damage and backbuffer repair per ordinary update, physical pixels | 2,073,600 | 22,142 |

The scene texture stores the unadjusted desktop. When a backbuffer is recycled, Strata restores the regions accumulated since its last use, draws the indicator if visible, and applies Night Light and software brightness once to the restored pixels. A change of white point or brightness repaints the entire output. Pre-correction capture and magnification also use full frames. The change reuses the existing damage history and GLES blend operations without allocating an extra color texture. An unknown buffer age can still require a full repair for a small host damage request.

The GPU-traced optimized P95 frame times ranged from 14.75 to 32.25 ms. The raw CSVs retain additional full-output submissions that occurred during a commit interval. Software-rendered command-stream time can include idle time between commands. Physical GPU bandwidth, battery use and scanout timing were not measured.

The 24 Quick Settings capture pairs matched outside the ticking panel clock. A further 12 pairs at 1280 × 720 covered independent and combined color changes, a native screenshot, and a brightness indicator appearing and disappearing. At 70% software brightness and 3000 K, a background pixel with RGB (24, 26, 48) appeared as (16, 12, 14) on the host. The native screenshot matched the source client across all 880,640 client pixels. Changing color submitted a full output, and the next two client updates each submitted 7,200 pixels. An EGL readback test additionally compares 150 frames using one through five simulated backbuffers against full redraws, including a missing buffer age.

## Magnified client updates and pointer motion

A maximized Wayland client updated two distant 60 × 60 squares on each commit. The nested 1920 × 1080 output used 150% scale, a stationary magnifier at approximately 1.414×, a Gaussian Quick Settings backdrop and Night Light at 3000 K. Each build ran three 12-second CPU-only trials and three with GPU timestamps. The table reports medians of the run summaries. Frame time and damage cover the 40-commit interval. Process CPU and peak sampled RSS cover the whole run.

| Metric | Previous magnifier | Retained-stage sampling |
|---|---:|---:|
| CPU frame time to host submission, P50 ms | 40.78 | 6.63 |
| CPU frame time to host submission, P95 ms | 57.14 | 10.74 |
| Process CPU time over 12 seconds, s | 7.84 | 2.32 |
| Peak sampled RSS, MiB | 213.44 | 213.40 |
| GLES command-stream interval, P50 ms | 40.10 | 5.77 |
| GLES output draw interval, P50 ms | 23.83 | 2.01 |
| Host damage and backbuffer repair per ordinary commit, physical pixels | 2,073,600 | 25,058 |

When the camera is stationary, Strata maps the changed source texels into output coordinates, includes a one-texel margin for linear filtering, and rounds the projected bounds outward. Changes entirely outside the crop still update the retained scene. The magnifier skips the host submission and leaves output buffer history untouched. The next pan samples the updated scene directly. Stage transitions and visible indicators use a temporary texture so the magnifier can sample the composed layers together.

A separate desktop replay with a static client moved the pointer across the output 40 times. Every submitted pan updated the full 1920 × 1080 image. Across three CPU-traced runs per build, median frame time changed from 26.18 to 14.96 ms, and P95 changed from 46.70 to 23.05 ms. The GLES implementation avoids copying the stable stage into a second full-size RGBA texture before sampling the new crop. The measured peak process RSS during the stationary trials was similar for both builds.

In the original timing replays, 23 of 24 captured image pairs matched exactly across the entire zoomed output. The remaining reference capture showed the preceding client state at the end of the burst. Both builds then ran with per-commit Wayland frame callbacks and a final acknowledgement before capture. All four image pairs in that replay matched, including the final cleared frame.

In a separate 1280 × 720 run at 2× zoom, changing an invisible client patch caused one evaluation with composition work and zero submitted frames in that patch’s update. Panning revealed the patch at the expected location. The captured client pixel was RGB (0, 255, 34) and its Night Light-adjusted host pixel was RGB (0, 178, 14). Twelve reference comparisons covered opening the magnifier, stationary and moving views, zoom changes, indicator appearance and dismissal, native screenshot capture and return to the normal desktop. Only the normal desktop comparison masks its live clock. An EGL readback test compares 240 frames against full rendering across fractional zooms, pans and up to five rotating buffers.

The measurements use nested Weston and llvmpipe. Physical GPU timing, power and display latency remain unmeasured.

## Retained Quick Settings layouts

At 1280 × 720 on Weston with llvmpipe, Quick Settings shared a geometry snapshot across painting, input, blur and transition queries. The previous build constructed its tile rectangles and device menus on each lookup. The adaptive replay posted six notifications through the private session bus and expanded and collapsed the history. The keyboard replay used Shift+Tab and Enter to expand and collapse the on-demand panel.

| Settled interaction replay | Layout builds | Reused layouts | Median build | Median reuse |
| --- | ---: | ---: | ---: | ---: |
| Adaptive density and notification history | 6 | 500 | 5.15 µs | 0.051 µs |
| Keyboard expansion and collapse | 3 | 541 | 5.55 µs | 0.068 µs |

The lookup timer starts after collecting geometry inputs. Adaptive mode still measures its visible notification history. With animations disabled, all eight capture pairs matched outside the 220 × 32 live panel-clock region. With animations enabled, six of eight pairs matched outside the clock at the original capture delay. The expanded adaptive frame differed in 871 pixels around the compact tiles. The keyboard-expanded frame differed in four pixels by a single channel level.

A separate 13-second replay started at the calendar, opened Quick Settings and the app grid, navigated and dismissed them. It used four llvmpipe workers, CPU frame tracing and three runs per build. Component tracing was disabled. The rows report medians across trials, including startup.

| Mixed shell workload | Previous layout | Retained layout |
| --- | ---: | ---: |
| Process CPU time | 5.38 s | 5.10 s |
| Peak sampled RSS | 178.0 MiB | 183.2 MiB |
| Peak sampled PSS | 157.8 MiB | 163.3 MiB |
| Submitted frames | 141 | 138 |
| Median CPU frame time | 33.43 ms | 32.86 ms |
| P95 CPU frame time | 49.97 ms | 45.45 ms |

Frame counts varied with scheduling. Peak RSS ranged from 176.2 to 181.5 MiB in the earlier builds and from 178.0 to 185.2 MiB after retention. These process measurements include the software GLES driver. They cannot attribute the process-wide memory difference to the single retained layout or establish a physical-GPU frame-time gain.

## Retained notification history

In the adaptive Quick Settings replay, computing the required notification space still sorted and grouped the inbox on each lookup. Painting, hit testing and transitions also asked independently for the same clipped card layout. The shell now retains both results. A message edit, expiry, pin change or per-app policy change can replace the active snapshot before the next paint. A scroll changes the clipped card layout while preserving the adaptive height.

| Nested interaction replay | Height builds | Height reuses | Card layout builds | Card layout reuses |
| --- | ---: | ---: | ---: | ---: |
| Separate island, automatic compaction | 9 | 550 | 10 | 173 |
| Merged history, actions, replacements and policy changes | 10 | 1,533 | 10 | 759 |

The second replay opened a notification with a Review action, replaced its body under the same ID, added a second source, expanded the history and closed the original ID. It then disabled and re-enabled the remaining test application's notifications through GSettings. Across the two replays all 14 settled 1280 × 720 screenshot pairs matched the preceding build outside the live panel clock. The tests used nested Weston, Yaru icons and llvmpipe. These comparisons cover painted output and hit targets reached by the replay.

A separate D-Bus stress workload filled the inbox with 64 messages from eight sources, replaced eight IDs and closed all 64. The component trace recorded 137 height builds and 137 card builds, including the initial empty state. Subsequent consumers reused the height 1,713 times and the cards 434 times during the 30-second recording. This conservative invalidation rebuilds on each replacement even when its text happens to occupy the same space. It avoids comparing all 64 bodies, sources and pin positions on every geometry lookup.

The paired microbenchmark uses a stable expanded history at the 64-message limit. A query asks for both the unclipped height and the clipped cards. Across seven alternating batches of 10,000 queries per path, the median batch cost per query was 7.39 µs with direct computation and 0.044 µs after warming both retained nodes. Both paths produced the same required height and bounds. This measures UI logic without painting, logging or D-Bus delivery.

| 22-second notification workload | Previous layout | Retained layout |
| --- | ---: | ---: |
| Process CPU time | 12.81 s | 12.27 s |
| Peak sampled RSS | 171.9 MiB | 169.9 MiB |
| Peak sampled PSS | 152.2 MiB | 150.0 MiB |
| Submitted frames | 306 | 308 |
| Median CPU frame time | 32.12 ms | 32.01 ms |
| P95 CPU frame time | 42.97 ms | 39.73 ms |

Each entry is the median of three trials with component logging disabled, CPU frame tracing enabled, four llvmpipe workers and one nested 1280 × 720 output. Software rendering and provider scheduling contribute to these measurements. The median frame cost changed by 0.11 ms. Hardware GPU timing, physical presentation latency and power consumption require separate measurements.

## Popup transition batches

Compact Quick Settings used to issue a separate texture draw for each piece of old popup background visible between the moving tiles. Each piece uses the same texture, offset and opacity. The transition now retains a list of disjoint device-pixel rectangles and submits that background once per frame. Calendar month rows and Quick Settings tiles likewise share one solid backdrop draw. Moving labels and icons keep their individual opacity, clip and paint order.

At 1920 × 1080 and 150% scale, the private Weston workload activated the Quick Settings expansion footer twelve times per run, with three rapid reversals. Three recordings per build used four llvmpipe workers, CPU frame tracing and GLES timestamps. All twelve density changes were acknowledged in every run.

| Median across runs | Previous compositor | Batched compositor |
| --- | ---: | ---: |
| Process CPU time in 12 seconds | 8.83 s | 8.41 s |
| Peak sampled RSS | 215.2 MiB | 215.4 MiB |
| Independent animation submissions | 29 | 33 |
| Independent animation frame time, P50 | 69.07 ms | 67.88 ms |
| Independent animation frame time, P95 | 124.23 ms | 107.83 ms |
| Software GLES composition interval, P50 | 21.02 ms | 17.92 ms |
| Software GLES composition interval, P95 | 39.77 ms | 30.16 ms |

Across the three changed runs, 7,978 transition rectangles took 4,823 draw submissions. That saves 3,155 submissions compared with drawing one rectangle per call at those exact sampled poses. These counters cover the animated popup layers and backdrop fills. Frame counts differ between runs. Earlier P95 frame times ranged from 77.7 to 137.1 ms. The virtual output and software driver missed 60 Hz for many frames in both builds. Physical GPU timing remains unmeasured.

An EGL readback test compares the batched texture and solid draws against drawing each rectangle separately. All 60 comparisons matched byte for byte on llvmpipe across output scales of 75%, 100%, 125%, 150%, 175% and 200%, five opacities and both the normal and instancing-disabled GLES paths. The test includes translucent source pixels and fills crossing the output edge. The eight nested Quick Settings capture pairs at 100% and 150% matched outside the live clock.

The calendar replay opened December, moved forward to January and returned. All three calendar contents matched. In the first opening capture the reference panel was still discovering Bluetooth, which changed the position of its status icons. After allowing both sessions to finish discovery, all three calendar screenshot pairs matched across the entire 1920 × 1080 output. The repeat submitted 181 transition rectangles in 97 draw calls. The profile archive includes both sets of captures.

## Texture preparation during popup animation

A popup frame samples at most two shell images. Previously every crop created a Smithay render element and looked up its source in the renderer’s texture cache. This repeated buffer locking and metadata retention for tiles drawn from the same image. Strata now resolves each sampled image once per composition pass and passes its handle to the layers. Rounded clips supply uniforms directly to the GLES draw. A new frame consults the existing context and buffer-commit cache, which handles a modified buffer or a recreated renderer.

The 1920 × 1080 nested Quick Settings replay used 150% scale, four llvmpipe workers and twelve acknowledged expansions or collapses per run. Across three changed runs, 4,086 textured layers needed 318 preparations, a 92.2% reduction at the sampled poses. In a separate focused test, preparing a warm 32-layer frame took a median of 8.187 µs with individual render elements and 0.326 µs with shared sources. This is the median of seven alternating trials of 5,000 frames and excludes draw submission.

| Median across three 12-second runs | Per-layer preparation | Shared preparation |
| --- | ---: | ---: |
| Process CPU time | 8.74 s | 8.41 s |
| Peak sampled RSS | 215.3 MiB | 215.6 MiB |
| Independent animation frame time, P50 | 65.28 ms | 65.92 ms |
| Independent animation frame time, P95 | 120.31 ms | 82.18 ms |
| Software GLES composition interval, P50 | 17.17 ms | 17.80 ms |
| Software GLES composition interval, P95 | 24.85 ms | 36.45 ms |

Frame counts and scheduling varied. One changed run submitted 13 independent animation frames with a P95 of 200.78 ms. The isolated test supports a reduction in CPU setup cost. The full replay shows no consistent frame-time improvement, and physical GPU performance remains unmeasured.

GLES readback compared shared-source draws with the original element draws at six scales, in both source orders, with and without instancing. All 24 comparisons matched byte for byte, including partially transparent pixels, stretched crops, disjoint damage, rounded clips and output-edge clipping. Two further comparisons covered a committed buffer edit on each renderer. Eleven settled nested capture pairs covered compact and expanded Quick Settings, keyboard focus and calendar navigation. Ten matched across the whole output. The remaining pair differed only in the panel clock.

## Damage during independent popup animation

The compact/full Quick Settings transition continued to repaint the entire stage on every autonomous render-thread frame even after sharing its input textures. The renderer now includes the previous pose and the current pose in the stage damage. Their bounds cover the destinations of the textured layers and the backdrop fills. The final animation frame restores the previous pose’s pixels after its layers disappear. A shell revision change, overview transition, capture or output reconfiguration can still require a complete repaint. When the stage rotates to another texture under pressure, the renderer reconstructs the whole stage before repairing the host buffer.

Three paired 12-second runs per build used the same 1920 × 1080 nested output, 150% scaling, four llvmpipe workers and twelve keyboard-activated density changes. Both builds used shared source textures. Each number below is the median of the three run measurements. Damage percentage averages the exposed pixel count over independent frames that actually drew popup layers in that run. Frame times include all submitted independent Quick Settings frames.

| Measurement | Full popup redraw | Bounded popup redraw |
| --- | ---: | ---: |
| Output pixels damaged per animated frame | 100% | 12.72% |
| Host-buffer pixels repaired per animated frame | 100% | 12.72% |
| Damaged output pixels across all submissions | 184.55 million | 87.57 million |
| Independent animation submissions | 33 | 172 |
| Render time, P50 | 66.06 ms | 16.15 ms |
| Render time, P95 | 136.58 ms | 48.84 ms |
| Software GLES composition interval, P50 | 17.78 ms | 6.17 ms |
| Software GLES composition interval, P95 | 33.62 ms | 13.11 ms |
| Total shell process CPU time | 9.06 s | 7.16 s |
| Peak sampled RSS | 215.4 MiB | 215.2 MiB |

All 509 independent frames that actually drew popup layers used partial output damage in the new recordings. Of 528 independent Quick Settings submissions, 194 exceeded the 16.67 ms CPU-side render budget. The old recordings exceeded the budget for all 88 such submissions. The host and its software GLES driver contribute to both measurements. Physical presentation latency, power consumption and hardware GPU times remain unmeasured.

All 42 offscreen GLES comparisons matched a full redraw, across six fractional or integer scales and seven successive poses per scale. The sequence includes reversing direction, moving partly offscreen, overlapping translucent crops, dismissal and a settled idle frame. Eight nested Quick Settings capture pairs matched outside the live clock. All three calendar capture pairs matched across the entire output. In the calendar replay, each independent month-animation frame that drew layers damaged 225,345 of 2,073,600 pixels (10.87%).

## Wayland buffer synchronization and idle dispatch

This comparison used two native Wayland clients under nested Strata on llvmpipe. One client exercised idle protocol round trips, SHM mapping and frame callbacks. The other made small alternating edits to a mapped SHM window. The host ran Weston, and the Strata output was 1920 × 1080 at 150% scale with four llvmpipe workers. The six 12-second recordings ran in reference, candidate, candidate, reference, reference, candidate order. Each recording captured 43 acknowledged paints and measured the final 40 requested edits. The table gives medians of the three runs per binary, including any panel repaint that occurred in the measured interval.

| Nested shared-memory workload | Previous build | Synchronized build |
|---|---:|---:|
| Render P50 | 4.21 ms | 4.09 ms |
| Render P95 | 10.20 ms | 10.22 ms |
| Composition P50 | 0.34 ms | 0.27 ms |
| Damaged output pixels | 325,800 | 325,800 |
| Repaired host pixels | 325,800 | 325,800 |
| Total process CPU time | 1.08 s | 1.03 s |
| Peak sampled RSS | 181.2 MiB | 181.1 MiB |

All 12 capture pairs matched outside the panel clock. The new idle probe completed 32 server round trips in 1.89 ms with 0 frame submissions during the probe. The same probe hit its three-second deadline on the previous build. The new build also delivered a frame callback to a mapped SHM client and displayed the GTK4 Settings Appearance page.

The explicit timeline protocol was absent on this machine. The protocol fixture exercises commit ordering with pollable plane descriptors, and fence unit tests cover completion and transfer failures. The timings above measure software-rendered SHM. Real DRM timeline transfer, DMA-BUF bandwidth, display scanout and end-to-end GPU latency still need a driver-backed run.

## Kernel plane validation and DRM writeback

An isolated x86-64 guest ran Debian Linux 6.12.117 with VKMS built from the matching Debian kernel sources. QEMU 10.0.13 used TCG. The guest had one active 1024 × 768 virtual output. Strata's normal binary issued atomic TEST_ONLY requests against that output. A separate Rust integration test submitted real frames to the guest's writeback connector.

| VKMS configuration | Accepted fullscreen primary | Accepted native-size overlay candidates | Rejected scaled overlay candidates | Writeback comparisons |
|---|---:|---:|---:|---:|
| Overlay planes enabled | 1 | 8 | 8 | 2 |
| Overlay planes disabled | 1 | 0 | 0 | 1 |

The compositor probe allocated buffers on a separate DRM file description and imported them with PRIME. VKMS accepted each overlay individually at its buffer size. Stretching the same buffer to fill the output returned ERANGE. With overlay support disabled, the kernel accepted the fullscreen primary.

The pixel fixture wrote its pattern through the producer mapping after import. It captured a precomposed primary frame in both configurations and a separate 137 × 75 overlay at (29, 47) in the enabled configuration. Every capture matched the coordinate-based reference across all 786,432 RGB pixels. The DRM atomic state reported in debugfs matched before and after the probe and again after restoring the writeback test's original display routing.

The nested Wayland check also mapped a shared-memory client and opened GTK4 Settings on llvmpipe. These results verify KMS request construction, PRIME import and writeback on a software driver. Physical plane savings, driver-specific modifiers, power and presentation latency require hardware measurements. The live shell still uses the nested presentation backend.

## Wayland client DMA-BUF import, presentation and release

A Wayland client sent a 1024 × 768 XRGB8888 primary and, for the overlay case, a separate 137 × 75 surface. The client committed producer-owned buffers over the socket. Strata kept their padded pitches (4,132 and 584 bytes), the implicit primary modifier and the explicit linear overlay modifier. The nonzero origins were 4,144 and 596 bytes. The live profiling hook tested the applied attachments on a worker. A VKMS integration test submitted the actual client framebuffers and held the Wayland attachments until the writeback fence, matching CRTC page flip and restoration of the previous scanout. The client then received its releases.

| Debian kernel and VKMS source | Source origin | Pixel result at 1024 × 768 |
| --- | --- | --- |
| 6.12.117, unmodified | (0, 0) | All three captures matched |
| 7.3.6, unmodified | (0, 0) | All three captures matched |
| 6.12.117, unmodified | (3, 1) | All 786,432 primary pixels differed with overlays enabled and disabled |
| 7.3.6, unmodified | (3, 1) | All 786,432 primary pixels differed with overlays enabled and disabled |
| 6.12.117, single-line offset change in a separate guest | (3, 1) | All three captures matched |

The three captures in a passing row cover the precomposed primary with overlays enabled, a second client surface on an overlay, and the primary-only configuration. An independent Pillow comparison decoded the PNGs from each guest's serial log. In both unmodified driver versions, KMS accepted the offset and GETFB2 returned the correct layout. The visible interior was displaced by another three columns and one row. Setting the 6.12 VKMS sampler's additional offset to zero accounted for the displacement. This experimental patch was confined to the guest driver. The comparisons reproduced the defect on both tested unmodified versions. Each guest restored its initial DRM state, including after a pixel failure.

The PRIME tests exercised aliased and distinct handles for two-plane buffers, partial-import cleanup, a rejected modifier and simultaneous imports on one DRM file description. The 7.3.6 driver also accepted both NV12 layouts and returned the submitted per-plane pitches and offsets. NV12 display color and physical GPU presentation remain unmeasured. These guests ran under QEMU TCG. They verify kernel requests, attachment lifetime and pixel correctness under the conditions above.

### Nested Quick Settings profile during the KMS sweep

A separate 1280 × 720 nested run opened Quick Settings above a repainting client, with a translucent radius-eight backdrop. The workload issued 43 paints over a 12-second recording. Native, CPU-sampling and heap profiles used separate shell processes. The host used Weston and llvmpipe with four renderer threads and had no accessible DRM primary node. The optional KMS path recorded the missing device and the shell completed all three recordings. KMS timing from the guests is separate from these nested frame costs.

The native run recorded 51 submissions across 167 evaluations. The 47 dispatch-driven Quick Settings submissions took 3.33 ms at the median and 42.91 ms at p95, including host submission. The shell consumed 1.41 CPU-seconds from startup through the last process sample. Peak RSS was 157.78 MiB and peak PSS was 137.87 MiB. In a separate smoke run, 32 idle Wayland round trips submitted zero additional frames, a shared-memory client received a frame callback, and the standalone GTK4 Settings window opened.

| Rank | CPU stack owner (108 samples) | Share | Live allocator stack owner at final checkpoint | MiB |
| ---: | --- | ---: | --- | ---: |
| 1 | Anonymous or JIT code | 34.26% | Renderer initialization | 42.93 |
| 2 | Desktop draw | 11.11% | Blur update | 13.32 |
| 3 | Shell main | 10.19% | Blur initialization | 12.87 |
| 4 | Renderer initialization | 5.56% | Wallpaper initialization | 9.01 |
| 5 | Blur update | 5.56% | Scene stage draw | 7.46 |
| 6 | libc | 3.70% | Scene stage preparation | 3.52 |
| 7 | Scene element draw | 3.70% | Desktop draw | 3.17 |
| 8 | Wallpaper initialization | 2.78% | Shell buffer | 1.58 |
| 9 | Typography initialization | 1.85% | Scene element draw | 1.14 |
| 10 | App session startup | 1.85% | Nested backend initialization | 0.33 |

These are disjoint sampled stack owners including allocations made by their callees. The raw data includes all ranks and cumulative allocation totals. This short run measures the software-rendered workload and missing-device fallback. Its timings do not quantify the cost or benefit of physical plane promotion.

## Native shell presentation on VKMS

The normal shell binary started directly on Debian Linux 7.3.6 with `--kms /dev/dri/card0 Virtual-1 --allow-software-rendering` and no parent display server. QEMU used TCG and Mesa used llvmpipe. A second process used GETFB2 to read the active primary framebuffer. Three 1024 × 768 captures included a 32-pixel shell panel over a maximized Wayland client. The test compared all 753,664 client pixels at each step. The solid background, the two colored squares, and the restored background each matched the independent reference exactly. Debian Linux 6.12.117 reproduced all three client images pixel for pixel, produced no new flips during the idle check, and restored its original plane state. A separate 7.3.6 run enabled the client-buffer profiler on the native session’s DRM master and reproduced the three images.

| Native workload | Current damage | Previous final GLES repair | Retained final GLES repair | Rotating KMS slot repair |
| --- | ---: | ---: | ---: | ---: |
| Add two 60 × 60 squares after a full repaint | 7,200 px | 786,432 px | 7,200 px | 786,432 px |
| Remove both squares | 7,200 px | 786,432 px | 7,200 px | 7,200 px |

The final GLES target persists across flips. The KMS slot still needs all changes made since it last appeared on screen. During this five-flip run the kernel confirmed every submission on the selected CRTC. The two sparse frames took 28.64 and 14.83 ms for the software transfer and 9.27 and 16.73 ms from commit to observed flip. These are emulated guest measurements. A 32-round-trip idle Wayland client produced zero additional flips.

An earlier capture caught the compositor acknowledging a new frame callback while the screen still showed the wallpaper. Frame completion used to drain pending callbacks from live surfaces, allowing a queued frame to acknowledge a later commit. Each submitted snapshot now records the last eligible callback on each mapped surface and popup. A protocol test exercises two queued acknowledgements followed by another commit. The final VKMS run captured the client directly after each acknowledgement without a fixed post-callback delay.

The normal private app session also opened Strata Settings on the native Wayland socket. The active-plane screenshot shows the Appearance page using Yaru and the dark color scheme. A second capture shows the compositor's Quick Settings. Settings used GTK4's Cairo renderer in this guest. Strata used GLES for both scenes. Missing connectors, an occupied DRM master and the absence of a matching hardware EGL device produced errors before visible presentation. SIGTERM and SIGINT restored the original kernel plane state. Separate VKMS writeback tests passed for the precomposed primary and a real client overlay at zero buffer offset.

The hardware path draws into exported scanout DMA-BUFs and can attach a producer fence. A GLES pixel test checks its copy orientation and sparse repair through a texture target. Actual physical display operation and driver-specific scanout buffer imports still need hardware validation.

## Fullscreen Wayland DMA-BUF promotion on VKMS

The normal Strata binary ran in a dedicated 1024 × 768 VKMS guest with GBM, Mesa llvmpipe and QEMU TCG. A separate fullscreen xdg-shell client sent real PRIME fds and waited for a Wayland frame callback before each independent GETFB2 capture. The pattern changes along both axes. The verifier compared all 786,432 RGB pixels in each of eight frames. Debian Linux 7.3.6 and 6.12.117 both matched all 6,291,456 pixels. The unchanged PRIME commit received its callback without a new page flip.

| Stage | Active primary plane |
| --- | --- |
| Initial PRIME buffer, replacement PRIME buffer | Client DMA-BUF |
| Callback-only commit | Same client framebuffer and kernel sequence |
| Fullscreen SHM buffer | Composited shell buffer |
| Return to PRIME | Client DMA-BUF |
| Visible SHM subsurface over the PRIME root | Composited root and child |
| Destroy the child | Client DMA-BUF |
| PRIME buffer with nonzero offset on VKMS | Composited shell buffer |

### Matched frame and process measurements

The 7.3.6 runs replayed the same eight stages with the same build. Frame cost is the render worker’s time through the confirmed page flip for stages 0, 2, 4 and 6. The process samples cover the initialized desktop through acknowledgement of stage 7. They include idle intervals during independent capture. Each row is one guest run. Peak RSS is the process high-water mark at the sampled checkpoints. PSS is the largest checkpoint value. These process counters exclude unaccounted device allocations. CPU time uses the sum of user and system ticks from the shell process. On this guest, one tick is 10 ms.

| Configuration | Median worker frame | Final GLES repair per eligible frame | Shell CPU | Peak RSS | Peak sampled PSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| Direct promotion, software transfer for composition | 17.87 ms | 0 px | 27.68 s | 198.33 MiB | 197.54 MiB |
| Composition for every frame, software transfer | 2,659.69 ms | 786,432 px | 53.59 s | 201.86 MiB | 201.00 MiB |
| Direct promotion, GLES transfer for composition | 10.89 ms | 0 px | 34.03 s | 202.23 MiB | 201.41 MiB |

On the three compositor fallback frames, the median transfer into a scanout slot took 789.21 ms with readback and 1,764.34 ms with GLES writing the imported slot. The GLES path attached a producer sync_file to the VKMS primary. Strata uses readback for the explicitly enabled software renderer by default and uses the GLES path on hardware. A direct frame uses neither transfer. GBM provides the guest with a working DMA-BUF import path for the client, including when a child surface requires composition. These timings measure an emulated software renderer and include no physical GPU benchmark.

### Regression and failure checks

The first mapping of a fullscreen client previously clamped its origin below the 32-pixel panel. The earlier capture records the exposed wallpaper and displaced client. Fullscreen windows now keep the output origin when they first attach a buffer. The dispatch and render checks exclude visible shell overlays and transformed, cropped or translucent client layers. A private Wayland regression changes the root transform, viewport and format through the wire protocol. Invisible panel clock and service revisions can advance without a fullscreen compositor repaint.

The client checked release after replacement and detachment. A separate run removed the original DRM framebuffer while a client was scanned out. Restoration returned EINVAL. The compositor retired the client framebuffer with RMFB, debugfs reported a disabled plane with FB_ID zero, and the fixture owner restored the original CRTC. The standalone Python collector also drove its own fresh fullscreen client and verified the capture sequence in the guest. The native standalone Settings run created an EGL OpenGL ES 3.2 context, attached a buffer through Mesa’s Wayland EGL surface queue and displayed the Yaru dark Appearance page. The guest used the GTK GL renderer and llvmpipe. That primary-plane measurement did not exercise physical GPU timelines or automatically promoted child surfaces.

## Native fullscreen subsurface overlays

The production Wayland server presented a fullscreen DMA-BUF and one opaque child surface on a dedicated 1024 × 768 VKMS connector. The test moved the child without a child commit, replaced each attachment independently, changed viewport size and stacking order, clipped and detached the child. It read the kernel’s active framebuffers and independently checked the CRTC checksum against generated RGB references. All twelve frames in each of the five final runs matched (47,185,920 displayed pixels across the runs). The direct and composited paths produced the same sequence of twelve checksums. Both kernels used Mesa llvmpipe in QEMU TCG.

The following medians cover the same six updates that can change a two-plane image. The callback-only step is excluded. The render interval includes the wait for a presentation event. CPU covers all shell threads between the replay command and its callback, at guest clock-tick resolution. PSS comes from the shell process’s smaps rollup. These measurements characterize these virtual machines. Panel behavior, GPU power, scanout bandwidth and physical frame deadlines require hardware measurements.

| Run | Render interval (ms) | Shell CPU (ms) | Repaired pixels | Shell PSS (MiB) | Peak sampled workload PSS (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 7.3.6, automatic promotion | 8.40 | 10 | 0 | 183.07 | 200.22 |
| 7.3.6, no overlay planes | 1,305.37 | 2,650 | 786,432 | 184.40 | 188.12 |
| 7.3.6, forced composition | 1,459.67 | 3,135 | 786,432 | 186.21 | 194.08 |
| 7.3.6, GLES scanout-slot transfer for fallback | 11.82 | 5 | 0 | 179.58 | 196.85 |
| 6.12.117, automatic promotion | 14.75 | 15 | 0 | 166.32 | 174.00 |

The automatic runs retained both framebuffer IDs across movement and skipped the page flip for a callback-only commit. In the GPU transfer control, the three composited fallback frames wrote a scanout DMA-BUF through GLES and passed a producer fence to KMS. Mesa executed GLES on the guest CPU. The primary-only run displayed the child through GLES and recovered direct primary scanout after detachment.

On Linux 7.3.6 the original assignment loop tried eight overlay planes for unsupported scaling and issued another 64 rejected tests while the layout stayed unchanged. The final build still tested all eight once and issued zero repeat rejections. A one-entry cache holds weak buffer identities and the destination rectangle after every eligible plane reports EINVAL or ERANGE. Moving the child or replacing a buffer permits another test. Transient errors remain retryable. The optimization avoids repeated DRM calls without retaining a client attachment.

A separate shutdown run stopped the compositor with both planes active and restored the saved DRM state byte for byte. Another removed the original framebuffer before shutdown. Restoration returned EINVAL, Strata retired both client framebuffers, debugfs showed zero active planes, and the fixture owner restored its original state. A private Wayland test also exercises sibling and grandchild rejection, alpha and shared-memory buffers, and output-edge eligibility at 125% scale.

## Fractional scanout, input and opaque regions

A fullscreen client on the 1024 × 768 VKMS output received an 820 × 615 logical configure at 125%. Its preferred-scale buffer was 1025 × 769. The old eligibility check rejected all twelve client steps. The new check accepts a one-to-one raster that covers the output and KMS samples the mode-sized region from its top-left. The test checks both the backing and the kernel’s source and destination rectangles. The 150% run used a 683 × 512 configure with a 1025 × 768 raster. At 175% these sizes were 586 × 439 and 1026 × 768.

A live client kept its fullscreen surface while Strata changed from 100% to 125%, 150%, 175% and back to 100%. Geometry and scale notifications reached the mapped client. While the old buffers were attached, a frame callback saw one composited plane. Eligible replacement buffers regained direct or overlay presentation. The twelve settled images matched analytic references at every pixel and the kernel’s CRTC checksums on Linux 7.3.6 and 6.12.117. The four transitional images also produced the same CRCs with forced GLES composition and with automatic plane selection on both kernels. Checks after source and child replacement verified client releases. The compositor restored the original KMS state on exit.

The table covers the same six changing child images at 125% on Linux 7.3.6. The render interval includes presentation. Process CPU is measured between the replay command and callback. PSS includes shared memory proportionally. The before run includes development-machine contention. Timings are guest observations from QEMU TCG and llvmpipe. The zero-repair count and selected plane IDs directly describe the change in workload.

| Run | Median render interval (ms) | Median CPU (ms) | Median repaired pixels | Median PSS (MiB) | Peak sampled PSS (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Before, normal automatic assignment | 1,631.41 | 3,270 | 786,432 | 193.82 | 193.82 |
| After, normal automatic assignment | 11.51 | 10 | 0 | 182.89 | 195.33 |
| After, forced GLES composition | 1,456.06 | 3,000 | 786,432 | 187.90 | 193.94 |

The nested input replay placed a client at logical (0, 32). At 125%, moving from physical (200, 200) to (995, 700) used to span (636.6211, 400.3906) logical units. The fixed pointer and touch paths both reported (636, 400). All four tested scales matched the expected coordinates within the Wayland fixed-point quantum.

Strata Settings kept its GTK viewport at 1102 × 822 logical units. Its EGL surface allocated 1378 × 1028 and 1929 × 1439 buffers at 125% and 175%. In the 2560 × 1440 captures, the word “Desktop” measured 70 × 18 pixels, then 99 × 25, then returned to 70 × 18. Before the opacity fix, 1,188 pixels along the lower window edge differed after the round trip. After the fix, the 1255 × 900 window comparison area matched pixel for pixel. The compositor clips client opaque regions, consumes region-only commits and rounds partial opaque boundaries inward on both the preferred-scale grid and the actual destination grid. Full-surface opacity retains the full raster.

These input and Settings measurements use a nested Wayland session. VKMS exercised the native atomic presentation API with software GLES. Physical GPU performance, hardware input and mixed-monitor scale changes still require separate tests.

## Inspecting shell controls and measuring calendar accessibility

The opt-in inspector queries the retained layouts of compositor-owned controls. Each snapshot contains logical output geometry, hierarchy, roles, names, bounds, focus and control state. A bounded worker serializes and writes the result. The nested fixture exercised panel focus, date selection, a real notification banner, Quick Settings navigation, power menu entry and return, and notification pinning. The replay found a hidden banner intercepting Tab after Super+S. Quick Settings, power and calendar entry now release the previous focus owner.

Six pairs of 1280 × 720 screenshots from the shipped reference and the inspected shell matched at every RGB pixel. Both sessions used Weston, llvmpipe and the Yaru icon theme. They ran side by side so the clock showed the same minute. The samples were the panel, full and compact Quick Settings, calendar, overview and application grid. A separate server test checked a disconnected reader, a busy socket, session locking, unlocking, fractional geometry and shutdown cleanup.

### Inspection costs on nested GLES

Each row summarizes 50 sequential requests after at least 750 ms without a submission. The round trip includes Python JSON decoding. CPU time is the change in each Linux thread’s scheduler runtime over the burst, divided by the number of requests. Dispatch time includes unrelated shell callbacks during that period. These timings come from a shared virtual host.

| Logical output | Scale | Surface | Median round trip (µs) | p95 (µs) | Dispatch CPU (µs/query) | Writer CPU (µs/query) | Submitted frames |
|---|---:|---|---:|---:|---:|---:|---:|
| 1280 × 720 | 100% | panel | 108.1 | 281.9 | 39.0 | 27.1 | 0 |
| 1280 × 720 | 100% | calendar | 323.0 | 1372.4 | 101.0 | 79.1 | 0 |
| 1280 × 720 | 100% | quick-settings | 183.3 | 373.6 | 56.5 | 40.1 | 0 |
| 1280 × 720 | 100% | power | 104.8 | 232.2 | 40.3 | 24.2 | 0 |
| 732 × 412 | 175% | panel | 53.5 | 2070.0 | 157.9 | 37.5 | 0 |
| 732 × 412 | 175% | calendar | 157.0 | 417.1 | 35.8 | 23.2 | 0 |
| 732 × 412 | 175% | quick-settings | 105.1 | 591.9 | 52.4 | 13.1 | 0 |
| 732 × 412 | 175% | power | 82.9 | 712.2 | 39.4 | 16.7 | 0 |
| 1463 × 823 | 175% | panel | 89.6 | 757.7 | 36.5 | 27.1 | 0 |
| 1463 × 823 | 175% | calendar | 181.1 | 2676.0 | 43.6 | 80.0 | 0 |
| 1463 × 823 | 175% | quick-settings | 86.8 | 165.7 | 23.4 | 14.5 | 0 |
| 1463 × 823 | 175% | power | 49.7 | 144.0 | 13.2 | 8.3 | 0 |

The three layouts submitted zero frames during 600 queries. At 175% the 1280 × 720 host clipped notification history below the full Quick Settings popup. A 2560 × 1440 host at the same scale had room for the history controls. The keyboard replay pinned and unpinned the message on both viewports where it was visible.

Formatting an ISO date ID and localized full date on each calendar query repeated work for 42 cells. The retained grid now initializes those strings on its first semantic read. Across seven alternating 1,000-build trials, constructing the 42 owned cell nodes took 38.11 µs directly and 7.33 µs with the retained strings, a 5.2× speedup for this operation. The cache occupied 3,647 bytes for the measured month, excluding allocator overhead. The grid releases it with the snapshot. Geometry, date selection and focus continue to follow live state. A persistent cache of the entire semantic tree would also need invalidation for focus, notification and provider changes. End-to-end query latency remained sensitive to host scheduling.

### Native VKMS check

The native `--kms` entry point ran on Linux 6.12.117 VKMS with QEMU TCG and llvmpipe. The 1024 × 768 output changed from 125% to 175% and back with the calendar open. It reported 820 × 615, 586 × 439 and 820 × 615 logical pixels, preserving the focused date and restoring its original bounds. The final run required both a matching semantic snapshot and a new KMS flip after each configuration change. GEM import cleanup, output writeback and restoration of the original plane state passed.

The first default-blur run exceeded the 22-second restore check. Its frame trace contained a 176.0-second software render. The final default-blur run with a longer observation window recorded a maximum frame cost of 139.2 seconds. The blur-disabled control recorded 8.8 seconds. These are emulated CPU/GLES runs and demonstrate a real cost on this fallback. Physical GPU timing and multi-monitor behavior require separate measurements. A stripped-down native guest omitted the notification service. The nested sessions verified that service over D-Bus.

The developer API and replay commands are documented in the [shell toolkit guide](SHELL-TOOLKIT.md) and [inspector instructions](../tools/profiling/README.md#inspecting-a-running-shell).

## Gaussian blur during fractional scale changes

The default eight-logical-pixel blur reaches 10 physical pixels at 125% and 14 at 175%. Crossing 12 pixels selected a different 25-fetch shader on the reference build. The revised implementation uses one program at every supported scale. At 14 physical pixels it combines adjacent texel weights into seven symmetric pairs, requiring 15 texture fetches per axis. It retains the original Gaussian sample positions beyond a 24-pixel radius, where pairing would require more fetches. The output and intermediate textures retain their full resolution.

| Calendar operation | Reference | Revised |
| --- | ---: | ---: |
| 1280 × 720 nested, transition to 175%, median of 15 submitted frames | 91.80 ms | 55.14 ms |
| 1280 × 720 nested, return to 125%, median of 15 submitted frames | 45.33 ms | 44.68 ms |
| 1024 × 768 VKMS, first submitted frame at 175% | 161.98 s | 24.27 s |
| VKMS scene update for that frame | 72.94 s | 9.93 s |
| VKMS composition for that frame | 86.80 s | 11.51 s |
| VKMS return to 125% | 15.52 s | 16.15 s |

The six nested sessions ran sequentially on Weston with single-worker llvmpipe. Each used five complete 125% → 175% → 125% cycles. Each sample matched the scale from the immutable render snapshot and a fresh submitted frame ID. The separate interval from writing Settings to observing the 175% frame and inspector reply was 1042 ms at the reference median and 1014 ms on the revised build. The build measured in this sweep checked for configuration changes once per second. The reported render times start when the render worker begins the frame.

Linux 6.12 VKMS exercised the normal `--kms` entry point with QEMU TCG, two llvmpipe workers and software scanout readback. A second reference run measured 182.30 s at 175%, and the initial revised run measured 22.60 s. The runs retained the same focused day and restored the initial 125% logical bounds. In one delivery guest the separate writeback unit test stopped reporting progress after its first GETFB2 result. The preceding scale replay, plane restoration and import cleanup had completed. The same test binary passed the primary and overlay pixel comparisons with zero differing pixels on a fresh card. A combined rerun measured 24.34 s at 175% and passed the writeback and restoration checks. The cause of the intermittent stall remains undetermined. Timing on a physical GPU and display remains unmeasured.

The pixel oracle applies the original bilinear 25-tap expression in two passes with an RGBA8 intermediate. It exposed a vertical edge error of 28 channel levels where offscreen texture wrapping could mix opposite edges. Clamping samples to the centers of the edge texels reduced the maximum error to one level at all 11 tested radii from zero to 96 physical pixels. Twelve nested shell screenshots covered the panel, both Quick Settings densities, calendar, overview and app grid at both scales. The largest channel difference outside the live panel clock was 3/255. Across the three native output captures the maximum outside the clock was 2/255. The evidence report includes both full-image and clock-excluded comparisons.

Repeated nested runs also exposed 11,252,860 bytes of session font files left behind after each SIGINT or SIGTERM. Both backends now use the same graceful shutdown handler. Separate signal tests observed successful nested process exits and zero retained font bytes. The Settings process uses libadwaita, gtk4-rs and a Relm4 main-window component. A private-bus test exercised remote panel and weather-gallery requests, reopening the window, and the lifetime of the child accent component. The compiled application also accepted all three deep links in one running process. Inside Strata, GTK selected GskGLRenderer for its Wayland window and the desktop portal reported Yaru icons and Ubuntu Sans 11.

## Live settings delivery and floating-window placement

The scale recorder writes a private configuration, waits for a fresh submitted frame carrying the requested scale, then queries the focused calendar date. Each nested arm used three sessions with five complete 125% → 175% → 125% cycles. The host was 1280 × 720 nested Weston with single-worker llvmpipe. Trials with varied intervals rotated 150, 400, 650, 900 and 350 ms pauses. Immediate writes can land just after a periodic poll for the entire trial. These two schedules measure different input timing.

| Nested median | Reference, 125% | Revised, 125% | Reference, 175% | Revised, 175% |
| --- | ---: | ---: | ---: | ---: |
| Save to observed frame and inspector reply, varied intervals | 671.3 ms | 78.6 ms | 631.4 ms | 81.6 ms |
| Rendering the matching frame, varied intervals | 45.2 ms | 58.8 ms | 52.0 ms | 52.1 ms |
| Save to observed frame, immediate writes in the watcher comparison | 993.7 ms | 77.3 ms | 996.3 ms | 102.9 ms |

Each table cell uses 15 scale transitions. The total includes writing the file, polling for frame submission at 25 ms intervals and reading the live inspector. Stage times in `samples.json` distinguish writing, observing submission and reading the inspector. The earlier immediate-write comparison predates the window-placement correction. The varied-interval delivery run exercised the final executable. GLES frame costs still exceeded a 60 Hz frame budget in this software fixture.

The Wayland loop now watches settings changes and wakes on validation results. The configuration worker retains the existing periodic reconciliation. A test wrote invalid JSON, recovered with a valid file, replaced it 101 times, moved and recreated its parent, deleted the file and edited an external symlink target. It verified the matching frame, logical bounds and focused date after each change. The test comparing two watcher implementations recorded 26 registrations on the settings directory when the source was recreated after each save and 2 with the parent descriptor retained. Both handled 24 same-value saves plus 24 unrelated writes without submitting a frame. The source is rebuilt when the directory moves, disappears or first becomes available.

The GTK4/libadwaita Displays page also exercised the real save path. The test found the Display scale combo box through AT-SPI, selected its percentage with keyboard events, checked the persisted file and matched the submitted frame. Selecting 175% took 1096 ms on the reference and 212 ms on the delivery build. The corresponding return to 125% took 869 and 65 ms. Each is one observed UI interaction.

The 175% Settings capture exposed an old floating-window position that extended past the new right edge. The compositor now fits positions using the same work-area bounds used on first map. In the two-window fixture, a 600 × 300 window at (80, 72) moved to (40, 60) as the work area shrank to 640 × 328 at 200%. The smaller window stayed at (112, 104) above it and received the test key at every scale. Replays also restored windows from Show Desktop and from another workspace. All three final captures had the same window bounds. Expansion kept the adjusted position. Fullscreen and maximized windows continue through the existing output configuration paths.

The Linux 6.12 VKMS guest used the native KMS entry point, QEMU CPU emulation and llvmpipe. It presented all three calendar scales, restored the focused day and original plane state, and passed GEM cleanup and primary/overlay writeback. The maximum RGB difference outside the live panel clock versus the previous native renderer was 0/255. The 175% frame took 20.20 s in the guest. Physical GPU latency and mixed-monitor behavior remain unmeasured.

## Retained shell labels and window-switcher textures

Each warm paint trial cleared a 384 × 280 logical target and drew 31 ink-centered calendar dates plus six labels, including Arabic and emoji. The eight-icon Yaru row was measured separately. Three processes per build ran seven batches of 100 paints at each scale, pinned to the same CPU. The reference and revised RGBA digests matched at every scale.

| Output scale | Reference | Glyph change alone | Shipping label paint | Retained layout bytes after this scale |
| --- | ---: | ---: | ---: | ---: |
| 100% | 1.614 ms | 0.054 ms | 0.051 ms | 20,280 |
| 125% | 1.688 ms | 0.075 ms | 0.085 ms | 24,176 |
| 175% | 1.886 ms | 0.141 ms | 0.135 ms | 27,998 |

The typography service keeps positioned glyphs in 64 sets of four entries. Each entry accepts at most 128 UTF-8 bytes. A miss shapes the label and replaces the oldest entry in the set. The same layout accepts different paint colors and origins. Its first ink-centered draw measures the visible bounds at the same coverage threshold used by the former painter. Under the same 37-label workload, an initial one-entry-per-set implementation took 0.275 ms at 175% in one seven-batch pilot. Resolving collisions within the same 256-slot budget reduced repeated shaping. Reported retained bytes include slot storage, label strings and glyph arrays. They exclude allocator metadata and the pre-existing shared font and Swash caches.

In three live nested Weston sessions per build, the test alternated right and left on the calendar at 175% and verified the focused ISO date. After two warm-up selections per session, the 72 remaining observations per build had median dispatch-thread CPU of 5.47 ms before and 4.42 ms after. Total process CPU went from 37.50 to 36.00 ms per action. Median submitted render time went from 31.83 to 31.37 ms with one-worker llvmpipe. This software renderer still missed a 60 Hz frame budget. These comparisons isolate the typography change. In three additional sessions with the shipping shell, main-thread CPU was 4.67 ms, total process CPU was 38.19 ms, and median frame time was 32.51 ms. The live replay establishes a reduction on the dispatch thread. Its overall frame time varied across runs.

### Window switcher

Six real GTK4 clients advertised separate application IDs, distinct colors and Yaru app icons. Holding the switcher shortcut opened the preview and five more key presses cycled through the windows. The test checked each presented title, posted a notification while the switcher remained open, then dismissed it. The table counts GLES calls before posting the notification. Every upload transferred RGBA8 pixels. Counts cover switcher badges.

| Visible badges | Implementation | Texture uploads | Total upload bytes | Textured draw calls |
| --- | --- | ---: | ---: | ---: |
| 6 at 125% | Separate textures | 36 | 518,400 | 36 |
| 6 at 125% | Retained page | 1 | 230,400 | 6 |
| 4 at 175% | Separate textures | 24 | 677,376 | 24 |
| 4 at 175% | Retained pages | 2 | 564,480 | 6 |

The 125% page occupies 230,400 bytes per pixel copy compared with 86,400 bytes across the six original textures. The renderer samples only the six badge rectangles. At 175% the six windows span two pages. A pilot retaining only the current page transferred 846,720 bytes as navigation wrapped. Retaining the previous page avoided the third upload. The two 175% pages occupy 564,480 bytes per copy while active. CPU backing pixels and GPU texture storage are separate. Dismissing the switcher releases both page sets once readers finish their frames.

Twelve gallery comparisons covered the panel, calendar, full and compact Quick Settings, overview and app grid at 125% and 175%. Sixteen switcher comparisons covered navigation, a live notification banner over the previews and dismissal. All matched outside the inspector-reported panel clock. An initial fixed-delay capture read the old selection from the nested host. The final replay waited for the expected title to appear before accepting each PNG. An independent offscreen GLES test compared overlapping, clipped, translucent sprites byte for byte with individual draws, with and without instancing.

The shipping binary also ran through native KMS on Linux 6.12.117 VKMS, using QEMU CPU emulation and llvmpipe. It presented the calendar at 125%, 175% and back at 125%. The focused day, three native output captures outside the panel clock, GEM import cleanup, primary/overlay writeback and restoration of the original DRM state passed. The 175% frame took 22.84 seconds under emulation. Physical GPU timing, scanout and mixed-refresh monitors require separate hardware validation.

## Wayland client frame callbacks

A maximized SHM client attached one opaque buffer, then repeatedly requested a frame callback and committed without changing any pixels. The original compositor acknowledged each completed render evaluation. On an unchanged desktop that let the client and compositor wake one another thousands of times per second. The output now releases completed callbacks at most once per refresh period. A single timer groups eligible surfaces and remains disarmed when nothing is waiting. Output mode changes update a pending deadline. Damage, input, screenshot completion and session-lock confirmation continue through their existing paths.

The nested seat used Weston 14, a 1280 × 720 output and one llvmpipe worker. The host presented at 60 Hz. A private Weston module advertised the rates in the table. Each entry is the median of three runs with at least 1.25 s per rate per run. All static stages submitted zero frames after the initial buffer. CPU includes dispatch and render threads with the frame trace enabled.

| Advertised rate | Unchanged callbacks/s before | Unchanged callbacks/s after | Shell CPU before, ms/s | Shell CPU after, ms/s | Changing content, callbacks/s before → after |
| --- | ---: | ---: | ---: | ---: | ---: |
| 30 Hz | 3,967 | 30.0 | 559 | 15 | 58.1 → 29.2 |
| 144 Hz | 4,253 | 140.8 | 558 | 47 | 60.1 → 59.0 |
| 59.94 Hz | 4,025 | 59.7 | 566 | 31 | 59.1 → 59.9 |
| Unknown after 59.94 Hz | 3,716 | 59.7 | 551 | 27 | 60.1 → 58.2 |
| 120 Hz | 3,947 | 119.1 | 544 | 38 | 56.6 → 59.9 |

Three more paired trials on the 60 Hz seat disabled the frame trace. Median unchanged callbacks fell from 5,280 to 59.5 per second. Compositor CPU fell from 554 to 20 ms per second, including a dispatch-thread reduction from 401 to 15 ms. Ending PSS was 149.6 MiB before and 145.7 MiB after. Median peak RSS was 167.6 and 163.9 MiB respectively. These short process-level memory samples include Mesa and the rest of the shell. They cannot isolate allocations belonging to the callback scheduler.

Pacing alone still woke fully covered clients. Strata now uses each completed scene's existing desktop and preview visibility results. Surface callbacks belong to a window tree, so a visible child or popup can keep the tree updating. A fully obscured tree's callback stays pending until the renderer samples it again. In the same 60 Hz session the covered window received 48 callbacks in 800 ms with pacing alone and zero after visibility filtering. A visible switcher thumbnail received 37 callbacks in 600 ms. Dismissing the switcher stopped callbacks to the covered window again. Revealing the window restored delivery, and both windows continued to update when partially overlapping. Five 1280 × 720 capture pairs matched outside the panel clock. The partial-overlap image contained 57,600 foreground window pixels above 822,797 background window pixels.

The timer adds up to one output period between a completed evaluation and the next client animation opportunity. Rendering, the host and OS scheduling can increase that interval. A separate test drove two output clocks in one Wayland dispatch loop, changed a one-second deadline to 120 Hz and checked marker order and lock epochs. On the live nested seat the locker confirmed 146 ms after a desktop callback at a synthetic 1 Hz. A second, already completed desktop callback stayed withheld through the lock and arrived 157 ms after the unlock request.

Native tests used the normal KMS entry point on Linux 6.12.117 VKMS, QEMU TCG and llvmpipe. On the virtual 60 Hz output, the reference delivered 470 unchanged callbacks in 1.50 s and the revised shell delivered 86 in 1.50 s. With changing content, both delivered 23 callbacks in about 1.56 s. The two 1024 × 768 primary-buffer captures were pixel-identical. A separate twelve-stage fullscreen DMA-BUF replay checked two direct states, seven overlay states and three composited fallback states against kernel CRTC checksums and expected pixels. GEM cleanup, primary/overlay writeback and restoration of the initial DRM state passed. Physical GPU timing and simultaneous mixed-refresh monitor presentation remain unmeasured.

## Settled desktops with mapped windows

A visible Wayland SHM client painted four warm-up frames, stopped requesting frames, then made one damaged commit after the idle interval. In three nested trials per build, the previous shell evaluated the desktop 40, 39 and 40 times in four seconds. The revised shell evaluated it zero times in each interval. Neither build submitted a new output frame during these intervals.

The output now retains the window stack, its positions and the scene revision from its last eligible snapshot. A surface commit advances the client revision when Smithay applies it, including commits previously blocked on buffer readiness. The output also checks mode, scale, shell state, display adjustments and focus-border geometry. Direct presentation and composition share this decision. Service polling still runs on the dispatch thread. Updates elsewhere in the session can conservatively invalidate the shared client revision.

An initial implementation invalidated the scene for any Wayland request batch. With a stationary mapped window, a second client issued 100 protocol round trips over two seconds. That implementation evaluated the renderer 22 times. The revised shell evaluated it zero times. Strata now observes popup destruction and the immediate removal of a subsurface role. The vendored Smithay callback supplies the former parent so Strata can also refresh the window's bounding box. Window order and positions are compared independently of client commits.

The nested seat ran at 1280 × 720 and 60 Hz using Weston 14 and one llvmpipe worker. Five further pairs ran with the frame trace disabled, alternating build order. Each idle interval lasted six seconds. The scheduler counters cover the compositor process and its worker threads. PSS was measured at the end of the interval and peak RSS covers the life of the process up to that point.

| Six-second idle workload, median of five | Previous shell | Revised shell |
| --- | ---: | ---: |
| Render-worker scheduler slices | 104 | 0 |
| Render-worker CPU, ms per second | 2.55 | 0.00 |
| Dispatch-thread CPU, ms per second | 5.17 | 4.60 |
| Whole-process CPU, ms per second | 8.33 | 5.56 |
| Ending PSS, MiB | 142.29 | 142.60 |
| Peak RSS, MiB | 162.57 | 162.98 |
| Next damaged commit to client callback, ms | 28.40 | 21.38 |

Four revised processes measured zero render-worker slices and the fifth measured three. The host and system services contribute variability to process CPU and callback latency. In a separate set of three four-second pairs with frame tracing enabled, median wake latency was 23.63 ms before and 33.55 ms after. The consistent change across these workloads is the removal of periodic render evaluations. Physical presentation latency and battery power remain unmeasured.

The visible test client mapped a 480 × 320 parent, attached an 80 × 40 synchronized child, moved it, destroyed its subsurface role, mapped a 60 × 40 popup, then destroyed the popup role. Both removals left the underlying wl_surface alive and issued no follow-up parent commit. The focus highlight changed 4,768 pixels and restored all of them on expiry. Eight before-and-after host captures matched across the full output. Killing the client with a child, popup or parent still mapped restored the desktop and a new client completed 32 round trips after each disconnect.

With a configured Gaussian panel blur the revised renderer evaluated zero frames during a 1.2-second quiet interval. Enabling a flowing Wave effect produced 28 autonomous submissions in a separate 1.2 seconds, with visible pixel changes in the panel. Restoring the static pipeline restored the measured panel pixels and zero autonomous submissions. A visibility replay withheld callbacks from fully covered clients and sustained them for live switcher thumbnails. A nested locker withheld a pending desktop callback through lock and delivered it after unlock. A callback-only client also followed synthetic output announcements at 30, 144, 59.94 and 120 Hz and retained 59.94 Hz through an unknown-rate announcement.

Linux 6.12.117 VKMS ran the same two shell binaries using the native KMS entry point, QEMU CPU emulation and llvmpipe. In one four-second interval each, desktop evaluations fell from 40 to zero, with zero flips in both. Guest compositor CPU was 129 ms before and 61 ms after. The first subsequent damaged commit took 70 and 89 ms respectively to reach its callback. The idle and resumed primary-buffer captures matched the reference build at all 1024 × 768 pixels. Exactly 3,600 pixels changed on the first paint after idle. Twelve more DMA-BUF plane captures covered direct presentation, overlays and composited fallbacks. Each matched the expected pixels and CRTC checksum. The guest restored the initial DRM state after each run.

## Mirrored DRM scanout on separate controllers

The regular Strata binary presented one logical 1024 × 768 Wayland desktop to two VKMS controllers. Three Linux 7.3.6 guests used the same twelve client stages, kernel, compositor build and llvmpipe renderer. Each stage’s active plane images and each controller’s kernel CRC matched the reference. The 72 controller images cover paired overlays, an overlay on just one controller, and forced GLES composition into a shared scanout DMA-BUF. The callback-only stage reused both preceding flip events. All fourteen commits in the forced GLES run supplied a producer fence to both primary planes.

| Measured on the emulated desktop | Overlay on each controller | Overlay on just one controller | Forced GLES to DMA-BUF |
| --- | ---: | ---: | ---: |
| Stages using direct / overlay / composition | 2 / 7 / 3 | 2 / 0 / 10 | 0 / 0 / 12 |
| Median changing-child frame including flip, ms | 7.06 | 1,311.50 | 2,537.44 |
| Shell process CPU for those changes, seconds | 0.08 | 18.59 | 27.05 |
| Scanout pixels repaired across those changes | 0 | 3,176,188 | 3,176,188 |
| Highest sampled shell PSS across all stages, MiB | 202.58 | 201.41 | 196.20 |

The changing-child measurements cover stages 1, 3, 4, 5, 7 and 9. CPU comes from guest process accounting at 100 ticks per second. PSS was sampled at the twelve client acknowledgements. Each column is a single replay under QEMU CPU emulation, so the frame samples include variable wait time and software raster costs. Physical GPU latency, memory use and energy require measurements on a real card.

When each controller has a compatible overlay, Strata imports the child once and tests its route across the entire group. When one controller lacks an overlay, sharing one composed primary keeps both images consistent and repairs the scanout image once. An extended desktop will need independent scene contents, deadlines and buffer lifetimes per output.

A separate 800 × 600 run put the selected primary connector at 60.317 Hz and the mirror at 56.250 Hz. The regular Wayland client observed one current, preferred mode at 56,250 mHz. Each of its three updates changed the expected 3,600 pixels, with identical images on both controllers. The group submitted no new flip during a 600 ms idle interval. Selecting either connector alone preserved the other controller’s framebuffer while a client ran. A mismatched 800 × 600 and 1024 × 768 pair was rejected with the entire DRM state untouched. After normal exits both controllers recovered their original framebuffer, mode and routing. The restoration comparison excludes the kernel’s diagnostic flags recording which fields changed in the preceding atomic transaction.


## Persistent GLES program binaries

A nested 1280 × 720 Quick Settings launch on llvmpipe used 19 linked programs. The optimized shell loaded all 19 from its cache on every warm launch, including Smithay’s built-in texture and solid programs. The 19 published entries occupied 155,099 bytes. The source-only control used the same executable, shader variants, driver, scene and settings.

| Median per launch | Source links | Strata binary reload |
| --- | ---: | ---: |
| Shader-link and load time, ms | 26.61 | 15.47 |
| Process launch through first submitted Quick Settings frame, ms | 337.66 | 332.52 |
| First frame render time, ms | 113.42 | 113.71 |
| Process CPU through first submission, ms | 330 | 330 |
| PSS sampled at first submission, MiB | 125.60 | 115.82 |
| Peak RSS sampled at first submission, MiB | 140.19 | 130.46 |

Nine source/reload pairs alternated their ordering after separate warm-up and population launches. Mesa’s normal disk cache was warm on both paths. In five additional pairs with Mesa’s disk cache disabled, median total link time fell from 78.33 to 25.68 ms and median launch-through-submission time went from 933.71 to 943.53 ms. The measurements support retaining complete program binaries for lower link costs and sampled memory. Rasterization, first draw and other startup activities still dominate this software-rendered scene.

All six nested shell gallery views at 125% scale matched the preceding build pixel for pixel with the cache disabled, during population and on reuse. A Quick Settings scene with Dual Kawase, refraction, luminosity, noise and derivative stages exercised 55 programs on a warm launch. The corrected texture-shader marker selects each alpha, opaque, external-texture and debug variant before the source is hashed. A GLES regression checks their expanded sources, uniform output after loading, and recovery from a driver-rejected binary.

Native VKMS at 1024 × 768 produced the same full-frame RGB image and kernel CRC `4f8d9b19` for source-only, empty-cache and warm launches. Each launch rendered into a DMA-BUF and submitted a producer fence. The failure replay replaced five published entries with truncated, corrupted, misplaced, unsupported-format and driver-rejected data. Exactly five programs relinked on the next launch, and all 19 reloaded on the following one. Hardware GPU performance remains unmeasured.

## Native display damage

The 1024 × 768 Cirrus replay alternated a 60 × 60 update six times, then changed two separated squares three times. On QEMU with Linux 6.12.117 and Mesa llvmpipe, a kernel probe on `drm_fb_blit` measured exactly what the driver copied. Each of the 22 images across the control and enabled runs matched its independent QEMU monitor capture. Both runs also restored the original monitor image.

| Nine sparse updates | Full driver updates | KMS damage clips |
| --- | ---: | ---: |
| Pixels changed on screen | 43,200 | 43,200 |
| Pixels copied by Cirrus | 7,077,888 | 43,200 |
| Median KMS submission through page-flip event | 18.29 ms | 2.39 ms |
| Median GL transfer into the scanout buffer | 14.94 ms | 18.94 ms |
| Median guest process CPU per change, sampled at 10 ms resolution | 60 ms | 70 ms |
| Median process PSS sampled after changes | 163.41 MiB | 146.27 MiB |

The enabled run created three blobs for the nine partial updates and reused them on the remaining six. One alternating update changed 3,600 visible pixels while the selected slot needed a full 786,432-pixel repair. Later alternating updates repaired 7,200 pixels and still sent only the 3,600 visible changes to the driver. The measured benefit is 99.39% fewer copied pixels on Cirrus. The timing and memory figures come from a single control-then-enabled replay under CPU emulation with cold and warm process caches. Physical-GPU frame latency, power and memory savings require separate measurements.

The 800 × 600 virtio-gpu run accepted both the single-rectangle and the two-rectangle hints. QEMU recorded full-resource flushes on alternating scanout buffers. Linux 6.12 virtio-gpu chooses that behavior whenever the attached framebuffer changes. Display-driver capability discovery alone cannot predict a bandwidth saving.

For takeover, virtio-gpu started with a console damage rectangle from (0, 16) through (168, 48), exclusive. Both exits restored the original framebuffer, plane geometry, rectangle bytes and complete RGB monitor image. The fixture kept a DRM file descriptor open after dropping master so that the kernel's last-close console reset could not replace the state being measured. The Linux VKMS fixture exposed no plane damage property. Its 22 samples matched between arms with DMA-BUF scanout targets and an input fence on each submission. A separate twelve-stage replay exercised direct, overlay and GLES transitions, followed by GEM import lifetime and writeback pixel checks.

## Native frame preparation during a pending flip

The dynamic triple-buffering path can prepare one queued desktop scene in its retained GLES texture while KMS presents the preceding frame. A separate thread waits for the last selected controller to confirm presentation and sends feedback to Wayland dispatch. Scanout still uses two slots. Strata starts the waiter on demand. A session with dynamic buffering off or an unavailable waiter continues to present synchronously.

Four fresh shell processes rendered the same 640 × 480 workload on Linux 6.12.117 VKMS and llvmpipe in a single-vCPU QEMU TCG guest. The order was enabled, serialized, serialized, enabled. The control used the same binary and adaptive queue limits. Each process ran six batches of seven changing commits. Intermediate commits could coalesce. The client checked the order of every callback and the guest read the active framebuffer after each batch.

| Single-output measurement | Serialized | Dynamic |
| --- | ---: | ---: |
| Batches measured | 12 | 12 |
| Median time through final callback per batch | 3,180 ms | 3,291 ms |
| Median shell CPU per batch | 3,055 ms | 3,180 ms |
| Median shell PSS sampled after a batch | 140.83 MiB | 150.40 MiB |
| Frames with preparation starting before the previous kernel flip | 0 | 24 |
| Total confirmed overlap across both processes | 0 ms | 134.77 ms |
| Longest confirmed overlap | 0 ms | 14.90 ms |

The dynamic path allowed the client to receive callbacks between the observed flip and the next flip in 22 of the 24 overlapping intervals. The first design consumed the flip on the render worker after its next draw. In an earlier single-output replay that draw finished as late as 4.31 seconds after a kernel flip. The dedicated waiter observed every overlapping flip within 5.08 ms in the four-process comparison. The comparison supports using a separate waiter to decouple feedback from a slow draw. Batch completion, CPU time and sampled memory were all higher with dynamic buffering on this software renderer. Physical GPU throughput, VRR behavior and power savings still need measurement.

On two mirrored VKMS controllers, 11 frames began preparation before the last controller flipped, with 74.39 ms of confirmed overlap. Every sampled framebuffer on both controllers matched its single-output reference. Turning dynamic buffering off and back on in a live session stopped and resumed overlap. Injecting a thread-creation failure preserved ordered callbacks and matching pixels. Terminating the compositor during a burst restored the original mirrored plane state. A nested session with an idle mapped client produced zero render evaluations and zero submissions in one second. A separate nested lock test withheld a desktop callback until unlock.

The profiling guide describes the burst client, KMS trace and pixel checker. The frame-pacing evidence archive includes the ten runs, raw traces, framebuffer captures and scripts.

## Packed shell icon atlases

Six GTK4 windows opened with distinct application IDs. The shell received one shortcut to open its window switcher and five more to select each window. The new GLES path packs unique badge images side by side and supplies each instance's source and destination separately. It preserves painter order and uses the same texture for repeated icons. Moving an unchanged sequence of images creates new geometry while retaining the imported texture.

| Six selections | Earlier upload bytes | Packed upload bytes | Upload reduction | Draw calls in each implementation |
| --- | ---: | ---: | ---: | ---: |
| Six distinct Yaru icons at 125% | 230,400 | 86,400 | 62.5% | 6 |
| Four visible at a time at 175%, two sets of distinct icons | 564,480 | 225,792 | 60.0% | 6 |
| One repeated icon at 125% | 230,400 | 14,400 | 93.75% | 6 |
| One repeated icon at 175% | 282,240 | 28,224 | 90.0% | 6 |

The previous page layout spent most of its storage on the space between the icons. Packing reduces CPU pixel storage and the RGBA bytes submitted to GLES by the same amount per page. The driver determines physical texture storage. A dedicated atlas program and a shared RGBA program both support six values per instance. Four describe the rectangle and two place the image independently of its atlas location. The shared implementation adds no program links when the switcher first opens. The dedicated prototype linked two extra variants on a cold open and loaded two additional binaries on a warm open. The shared build uses the same 19 programs as the reference in this workload.

| 175% nested, median | Earlier layout | Packed, dedicated program | Packed, shared program |
| --- | ---: | ---: | ---: |
| Synchronized badge draw through completion | 627 µs | 505 µs | 507 µs |
| Full submitted frame | 36.73 ms | 36.68 ms | 37.95 ms |
| Process CPU per selection | 41.52 ms | 41.54 ms | 42.72 ms |
| Dispatch-thread CPU per selection | 4.31 ms | 3.92 ms | 4.05 ms |
| Key through observed dispatch frame | 44.39 ms | 43.70 ms | 44.90 ms |
| PSS sampled after the frame | 148.56 MiB | 144.17 MiB | 145.34 MiB |

The ordinary timing comparison used nine fresh nested shells with one llvmpipe raster worker, six real GTK clients and three allowed host CPUs. The process order rotated across three rounds. Each process supplied 24 selections after six warm-up presses, giving 72 measurements per implementation. A separate two-process replay per implementation drained preceding GPU work and measured the badge call through completion, giving 48 synchronized samples per implementation. This synchronization changes the workload. The source and debug variants of the shared program remove the first-open link cost, keep the single-draw batch, and reduce median synchronized draw time by 19% on this renderer. The complete shell frame and process CPU medians rose slightly in the shared implementation. Physical GPU frame time and power remain unmeasured.

The full 1280 × 720 host framebuffer matched at all 48 switcher comparisons, including the notification above the window previews, dismissal, repeated icons and forced shader rejection. Rejection used 36 ordinary textured draws at 125% and 24 at 175% across the six selections. All six shell gallery surfaces also matched. An offscreen GLES test compared every RGBA byte for overlapping translucent sprites, clipping, three output transforms, custom texture overrides, and both instanced and triangle-batched rendering. Moving the sprites retained their GLES texture ID while an older snapshot still held its original coordinates.

On Linux 6.12.117 VKMS the reference and shared builds presented identical 1024 × 768 Quick Settings framebuffers with kernel CRC 4f8d9b19. Both restored the initial plane state. The guest repeated the atlas readbacks and passed the GEM lifetime and writeback tests. It used llvmpipe under QEMU CPU emulation. The interactive switcher comparisons used the nested Wayland backend.

## Partial uploads and composition for shell controls

A fixed-clock calendar replay alternated the next and previous day at two fractional scales on a 1280 × 720 nested Wayland output. Each implementation ran in three fresh processes per scale, with 24 measured selections per process after two warmups. The order rotated across three rounds. All used Yaru, one llvmpipe worker and three allowed host CPUs. The middle column isolates the effect of retaining and updating the shell texture while continuing to compose a full frame.

| Median per selection | Earlier renderer | Partial upload only | Partial upload and composition |
| --- | ---: | ---: | ---: |
| 125% raster upload | 2,969,600 bytes | 7,680 bytes | 7,680 bytes |
| 125% output damage | 921,600 pixels | 921,600 pixels | 1,920 pixels |
| 125% submitted frame | 30.84 ms | 31.10 ms | 2.12 ms |
| 125% process CPU | 34.40 ms | 33.68 ms | 5.74 ms |
| 125% dispatch CPU | 3.20 ms | 3.16 ms | 3.11 ms |
| 125% compositor PSS | 138.68 MiB | 119.27 MiB | 125.64 MiB |
| 175% raster upload | 3,622,668 bytes | 17,920 bytes | 17,920 bytes |
| 175% output damage | 921,600 pixels | 921,600 pixels | 4,480 pixels |
| 175% submitted frame | 35.76 ms | 32.14 ms | 2.26 ms |
| 175% process CPU | 40.32 ms | 36.08 ms | 6.98 ms |
| 175% dispatch CPU | 4.63 ms | 4.24 ms | 4.25 ms |
| 175% compositor PSS | 142.52 MiB | 126.25 MiB | 106.50 MiB |

Retaining the upload saves 99.74% and 99.51% of the transferred RGBA bytes on these focus changes. The 125% upload-only prototype had approximately the same frame cost as the earlier renderer. Reusing those rectangles during composition reduced the total frame and process CPU costs at both scales. The comparison itself costs CPU and retains one reference to the previous CPU raster per output. Snapshot equality skips the comparison when the allocation is shared. PSS includes the software driver and varies between processes. The measurements do not establish physical GPU latency or power savings.

All measured runs compared four complete host RGB images and the selected date. Additional full-frame comparisons covered rapid input, month navigation, six gallery surfaces and 13 interactions in each Quick Settings density, including the calendar, notification banner, pin action and power menu. A rejected GLES subimage took the full import and repaint path, produced the reference image, then resumed partial updates. An offscreen readback test also rejected the replacement import, verified that the cache released the partially updated texture, and compared every byte after recovery. Lock testing confirmed that a queued desktop callback was withheld until unlock.

In the Quick Settings interaction replay, 6 of 10 submitted dispatch frames in full mode and 10 of 15 in compact mode carried partial damage. The smallest changed region was 208 pixels in each density. The earlier renderer requested all 921,600 output pixels on all 14 full-mode and 15 compact-mode dispatch submissions. Input coalescing and transitions can change the number of submissions between runs.

On the native DRM/KMS path, a 1024 × 768 VKMS output at 125% used GLES and a scanout DMA-BUF in a Linux 6.12.117 QEMU guest. All seven complete RGB captures matched the earlier renderer and the kernel CRTC CRC. Advancing the panel clock by one second transferred 832 bytes and submitted 208 changed pixels. The minute change transferred 2,496 bytes and submitted 624 pixels. On one of the second changes the acquired scanout slot needed a full 786,432-pixel repair. The following second change needed only 208 pixels of repair. Live accent changes transferred 10,240 bytes for the raster and conservatively requested a full output repaint. Both processes restored the original plane state. The same guest passed the GEM import-lifetime, KMS writeback and offscreen GLES rejection tests. These are virtual-device correctness measurements.

## CPU painting of rounded shell controls

In an initial CPU recording at 175%, rounded-rectangle painting accounted for 172 of 383 samples during repeated calendar navigation. The previous painter evaluated circular coverage along straight sections of large popovers. We compared narrowing the two side strips, sharing coverage across flat horizontal edges, extending solid spans into corners and changing the arithmetic used by translucent spans. Narrowing the side strips helped popovers but had little effect on circles. Diagonal bounds enlarged the fully covered part of a circle without a square root per row. Packing two independent 16-bit channels into each native 32-bit operation reduced translucent fill time while retaining 8-bit source-over rounding. Using 16-bit scalar intermediates or explicitly iterating over 16-byte blocks showed little benefit by themselves.

| CPU-only paint at 175%, median per shape | Earlier renderer | Narrowed side strips | Shipping |
| --- | ---: | ---: | ---: |
| Opaque dark popover | 3.85 ms | 1.11 ms | 0.73 ms |
| Translucent light popover | 6.34 ms | 4.67 ms | 1.25 ms |
| Outlined focus card | 495 µs | 399 µs | 158 µs |
| Calendar day circle | 160 µs | 161 µs | 95 µs |
| Overview cutout | 2.07 ms | 0.44 ms | 0.26 ms |

Each of the nine trials per implementation and shape painted repeatedly into a preallocated raster. The trial order rotated, and the checker hashed the resulting raster after the timed iterations. All variants matched. The toolkit's regression tests also compare every premultiplied RGBA byte against an independent per-pixel coverage implementation at seven scales and exercise all 16,777,216 source-channel, destination-channel and alpha combinations.

The complete shell comparison used three fresh nested Wayland processes per build at each scale, rotating the order across rounds. After two warm-up keys each process supplied 24 measured calendar selections, 72 per build and scale. The harness waited for both a submission and the expected focused date. These timing runs started after the other test jobs finished.

| Median per settled calendar selection | 125% earlier | 125% shipping | 175% earlier | 175% shipping |
| --- | ---: | ---: | ---: | ---: |
| Dispatch CPU | 3.17 ms | 1.62 ms | 3.90 ms | 2.25 ms |
| Process CPU | 5.81 ms | 4.18 ms | 6.63 ms | 5.59 ms |
| Render through host submission | 2.27 ms | 2.30 ms | 2.37 ms | 2.83 ms |
| Key through observed focus | 9.99 ms | 10.04 ms | 9.98 ms | 10.30 ms |
| Sampled compositor PSS | 127.22 MiB | 127.50 MiB | 129.64 MiB | 129.46 MiB |

The GLES work for each selection stayed at one 7,680-byte upload and 1,920 changed pixels at 125%, or one 17,920-byte upload and 4,480 changed pixels at 175%. The painter has no heap allocation of its own. Process PSS varies with the renderer and process lifetime.

The paired sampling run sent the same 540 keys at 24 ms intervals to each shell. The reference produced 474 submissions and attributed 168 of 447 CPU samples to rounded painting. The shipping build produced 416 submissions and attributed 31 of 391 samples to the shared painter. Key coalescing and startup changed the number of submitted frames. The separate settled-navigation replay above samples one confirmed selection at a time.

| Rank | Shipping CPU stack owner | Samples | Shipping live-heap stack owner | MiB |
| ---: | --- | ---: | --- | ---: |
| 1 | Anonymous or JIT mapping | 148 | Host graphics initialization | 42.93 |
| 2 | Graphics submission | 59 | Blur construction | 12.87 |
| 3 | Rounded shape painting | 31 | Wallpaper construction | 9.01 |
| 4 | Comparing shell raster rows | 16 | Gaussian program compilation | 7.53 |
| 5 | Shell buffer construction | 14 | Stage drawing | 7.27 |
| 6 | Mesa Gallium | 13 | Blur update | 3.57 |
| 7 | Host graphics initialization | 13 | Stage preparation | 3.52 |
| 8 | Compositor main | 12 | Shell texture preparation | 3.50 |
| 9 | Blur scene drawing | 6 | Shell buffer construction | 3.46 |
| 10 | Label pixel painting | 6 | Wayland scene element drawing | 1.64 |

These are disjoint stack-owner rankings. The anonymous mapping has no symbol attribution. Live allocations in the final heap checkpoint totaled 96.94 MiB before and 96.96 MiB after. Each run sampled a separate process under tcmalloc. The shipping heap run submitted 374 frames, compared with 331 in the reference. The largest source of cumulative allocation traffic was the combined shell raster in `Shell::buffer`, which accounted for 1.26 GiB across the shipping run. Live heap and process PSS include different kinds of memory.

The nested comparisons matched every RGB pixel across light and dark galleries, navigation at both scales, and full and compact Quick Settings, including notification pinning and the power menu. On Linux 6.12.117 VKMS the seven primary-plane captures and CRTC CRCs matched the preceding release through clock and accent changes. The native shell restored the original plane state and passed GEM lifetime and writeback tests. These runs used llvmpipe. Physical GPU frame time, display latency and power remain unmeasured.

## Reusing released shell raster allocations

The rounded-control profile attributed 1.26 GiB of cumulative allocation to the combined shell raster during calendar navigation. Retaining its GLES texture had reduced transfers, but each new UI revision still requested a new full-sized pixel vector. An independent glibc hook confirmed one 2,969,600-byte or 3,622,668-byte dispatch-thread allocation per key at 125% and 175% respectively.

The UI pool can now recover a previously published vector when Smithay transfers sole ownership back to the painter. It tracks two snapshots at one physical size. One slot can hold the current frame while an older allocation becomes reusable. Tracking additional sizes would retain more memory across popover changes. Reclaiming the currently sampled vector would violate the transition and render readers' ownership. A busy reader therefore keeps its allocation, while the UI can proceed with fresh storage. Reuse costs a full zero-fill. The private shell toolkit exposes this behavior to the component profiler.

| Nested calendar selection | 125% reference | 125% pooled | 175% reference | 175% pooled |
| --- | ---: | ---: | ---: | ---: |
| Full raster allocations across 72 measured keys | 72 | 0 | 72 | 0 |
| Median dispatch CPU per selection | 1.69 ms | 1.63 ms | 2.00 ms | 2.05 ms |
| Median process CPU per selection | 4.78 ms | 4.33 ms | 5.44 ms | 5.23 ms |
| Median render through host submission | 2.50 ms | 2.26 ms | 2.68 ms | 2.76 ms |
| Median sampled compositor PSS | 130.12 MiB | 127.64 MiB | 129.50 MiB | 129.74 MiB |

Each implementation ran in three fresh processes at each scale. Each process received two warm-up keys and 24 measured keys on the same private Wayland seat under llvmpipe. One GLES upload still transferred 7,680 or 17,920 bytes per key. All 24 paired host screenshots matched. The allocation counts come from actual calls on the compositor's dispatch TID. The small variations in per-frame timings and PSS include driver and scheduler effects.

A separate tcmalloc replay bracketed precisely 100 confirmed selections at 175% between heap checkpoints. Cumulative process allocation in this interval fell from **375.95 MiB to 30.57 MiB**, a **91.87% reduction**. The new component trace counted two initial allocations and 101 reuses over startup and all 102 keys. Reuse took a median 134 µs to recover and clear the raster under instrumentation. The largest remaining allocation owners during the measured interval were blur scene drawing (12.75 MiB), stage restoration (6.40 MiB) and blur presentation (6.40 MiB). Further traffic came from checking focused dates through the inspector. Final live heap was 96.90 MiB in the reference process and 92.87 MiB in the pooled process. Those process totals include memory outside the raster pool.

The reference and pooled compositor matched through rapid navigation, month changes, live scale changes, popup dismissal, six gallery surfaces and 13 interactions in each Quick Settings density. Across the Quick Settings flows the pool reused existing storage five times in full mode and nine times in compact mode. Scale and layer changes exercised fresh allocations. A lock epoch withheld queued desktop callbacks until unlock. On Linux 6.12.117 VKMS, all seven complete framebuffers and CRTC CRCs matched the preceding release. The guest passed the buffer-ownership, GEM lifetime and writeback tests and restored its original plane state. Physical GPU timings and power remain unmeasured.

## Shell effect culling and weather damage

The allocation stacks from the raster-pool study attributed much of the remaining calendar traffic to llvmpipe texture draws. During a focused date change the stage scissor excluded the panel, but GLES still received its blur draw. A populated weather card also caused a full stage repaint on every key and animation tick. Strata now checks effect bounds before submission and publishes the weather shader as a physical layer. An independent render-thread sample damages the layer once per tick.

At 125% and 175%, each of 24 recorded date changes without a forecast took four GLES draws before culling and three afterward. Over a separate 100-key 175% run the process allocated 30.65 MiB before and 24.20 MiB afterward. The scene-drawing stack alone fell from 13,372,096 to 6,677,600 bytes. These cumulative allocations include llvmpipe and the accessibility inspector. Per-process PSS stayed within 0.2 MiB between medians at each scale on the calendar without a forecast.

With the static Oslo forecast visible at 100%, date navigation damaged 1,536 pixels on every measured key. The preceding build damaged all 921,600 pixels. Actual draws fell from six to four and both builds transferred 6,144 overlay bytes per key. During independent weather animation, every measured tick damaged 3,136 pixels at 100% or 4,900 at 125%. The shader phase stays stable between ticks, including when another part of the shell is repaired.

The following medians come from three trials of 24 confirmed keys per build and workload. They use a 1280×720 private Weston seat, one llvmpipe worker, the system allocator and CPU affinity 0–2. Draw recording and heap sampling ran separately.

| Key selection workload | Reference render ms | Updated render ms | Reference process CPU ms | Updated process CPU ms |
| --- | ---: | ---: | ---: | ---: |
| Calendar, 125% | 2.578 | 2.321 | 4.634 | 4.385 |
| Calendar, 175% | 2.411 | 2.556 | 4.433 | 5.037 |
| Calendar with rain forecast, 100% | 33.135 | 2.095 | 35.176 | 3.734 |

The forecast case removes a full-output repaint. Timing on the calendar without a forecast varied with scale. At 175% the measured median render time increased even though every measured selection issued one fewer draw. Preserving the original texture mappings and applying a bounds test avoids another full-size cached texture and a separate invalidation protocol. Overlapping effects still go through the scissor, and new backdrops still capture the full output.

Across nested and VKMS runs, all 111 paired full-output RGB captures matched. These include three deterministic rain shader phases at each of two scales, interactive full and compact Quick Settings, calendar, power, stacked notifications, and sparse client updates with Quick Settings open and closed. Both moving-client cases submitted 42 partial frames per build. Separately captured real rain animation changed inside the shader bounds, advanced on the render thread, returned to the original image when disabled and stopped submitting after close. The seven native calendar frames also matched the reference CRTC checksums. The GEM import and VKMS writeback tests passed, and the guest restored the previous display state. Physical GPU timing and power remain unmeasured on this host.

## Idle render thread with a calendar or Quick Settings open

The dispatch thread formerly sent a fresh snapshot at each 100 ms service poll whenever a popover was open. The renderer evaluated the frame, found no damage and went back to sleep. The updated dispatch path compares the same per-output scene inputs used on the desktop after collecting provider changes. A terminal weather error with identical availability and forecast also preserves the raster. GNOME animation-policy changes explicitly invalidate it.

A mapped Wayland client held its last buffer throughout each three-second idle sample. The inspector checked the popover before and after. The compact panel measured 400 × 172 logical pixels and the full panel measured 400 × 282. The following render evaluations come from a traced trial. Render CPU is the median of three separate trials per build with tracing disabled. Values are milliseconds of CPU time per elapsed second.

| Open surface | Previous evaluations | Updated evaluations | Previous render CPU | Updated render CPU | Previous process CPU | Updated process CPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Calendar | 30 | 0 | 3.033 | 0.000 | 8.247 | 8.226 |
| Quick Settings | 30 | 0 | 2.556 | 0.000 | 7.749 | 4.864 |
| Compact Quick Settings | 30 | 0 | 3.650 | 0.000 | 10.247 | 5.255 |

The updated renderer recorded zero scheduling slices in all nine untraced idle samples. Dispatch still polled providers and deadlines. A second workload repeatedly damaged the mapped client after a 215 ms quiet interval. Each build received 24 post-idle callbacks for the calendar and full Quick Settings. For compact Quick Settings three trials alternated implementation order and recorded 72 callbacks per build. Elapsed values include client buffer preparation, presentation and callback pacing.

| Open surface | Previous median wake-to-callback | Updated median | Previous p95 | Updated p95 |
| --- | ---: | ---: | ---: | ---: |
| Calendar | 11.76 ms | 8.43 ms | 32.19 ms | 45.89 ms |
| Quick Settings | 21.82 ms | 6.92 ms | 48.47 ms | 33.80 ms |
| Compact Quick Settings | 8.22 ms | 17.93 ms | 95.62 ms | 50.47 ms |

Compact trial medians ranged from 5.80 to 18.81 ms before the change and from 5.79 to 28.61 ms afterward. The pooled compact median increased in this nested test. These times include host scheduling and software rendering. Suppressing idle work established a render-thread CPU saving, while post-idle callback latency varied across runs.

At 175% scale a local GNOME Weather provider returned an unavailable error after the calendar had settled without a forecast. The preceding build allocated another 3,622,668-byte raster and submitted a full frame. The updated build allocated zero raster bytes and submitted no frame for this reply. Across the ten-second checkpoints the process allocated 8.82 MiB before and 4.10 MiB after the change. Both samples include application indexing and service polling. The interval rank tables include their individual costs.

Callback-only clients continued to receive paced callbacks with zero presentations. Commits with visible damage produced one presentation per measured callback in each view. A live rate-change sequence confirmed callback delivery at 30, 144, 59.94 and 120 Hz. During idle measurements the renderer slept at all four rates, including after the host supplied an unspecified refresh value.

Independent weather and wave-blur animations continued while the popovers were open. Turning off animations through GNOME’s GSettings interface restored the static pixels and stopped frame submissions. Across nested and VKMS runs, 49 pairs of complete RGB outputs matched, including power, notifications, compact Quick Settings, animation restoration and seven native clock or accent updates. The seven KMS framebuffer checksums matched the reference CRTC readings. Native session restoration, GEM handle lifetime and VKMS writeback passed. The tests used llvmpipe on a private Weston seat and in a disposable VKMS guest. Physical GPU energy and timing remain unmeasured.

## Raster cache lookups and clock preferences on dispatch

Two runs compared the same preview profile before and after changing the raster cache key and clock preference lookup. Both nested Wayland shells used a private Weston seat, llvmpipe, 175% output scale and a fixed civil clock. The profiler took cumulative allocation checkpoints after the initial frame. One workload left the calendar open for ten seconds and delivered an unavailable weather reply. The other held Quick Settings open over a mapped client and completed 240 sequential Wayland frame callbacks with unchanged pixels. Neither workload submitted another frame during its checkpoint interval.

| Cumulative bytes allocated in the interval | Calendar before | Calendar after | Callback workload before | Callback workload after |
| --- | ---: | ---: | ---: | ---: |
| Shell raster lookup, including callees | 59,270 | 3,770 | 156,908 | 1,508 |
| Of those bytes, string formatting | 55,500 | 0 | 155,400 | 0 |
| Clock preference reads | 94,500 | 0 | 37,800 | 0 |
| Entire process, including indexing and service work | 4,303,856 | 4,153,985 | 3,802,311 | 3,609,582 |

Each checked path charges its stack once to the closest project owner. Text formatting accounted for all of the measured savings within the raster lookup. A structured key compares borrowed text and scalar inputs on a hit. A miss copies the text needed to identify the newly painted snapshot. This preserves direct comparison of focus and other interactive inputs without requiring each input handler to maintain a generation counter. The panel clock keeps two GSettings subscriptions for its lifetime. Value and writability notifications mark its preferences stale, and changed Strata overrides also trigger a read. A stable clock checks four optional booleans on refresh. The remaining raster lookup allocations in both workloads included GLib and GIO calls.

The two targeted owners saved 150,000 bytes across ten idle seconds and 193,200 bytes across 240 callbacks. The latter works out to 805 fewer allocated bytes per completed callback for this workload. The counts measure allocation traffic. CPU time, resident memory and physical GPU power require separate measurements. Application discovery and parsing still contributed most of the calendar workload’s allocations.

A separate test used a real keyfile GSettings backend and drove eleven transitions through the running shell. The inspector and rendered outputs agreed on seconds, 12-hour format, weekday, date, overrides and resets, including an explicit desktop value equal to the schema default. Full-frame RGB comparisons matched for all eleven clock captures, six gallery views, 26 full or compact Quick Settings and notification captures, and seven native VKMS captures. VKMS also produced matching CRTC checksums for those seven frames. Physical GPU validation remains open.

## Background application catalogue

A file monitor on one desktop entry observed the shell reread it twice, about fifteen seconds apart, while the calendar stayed on its initial frame. Periodic discovery also checks external conditions such as whether a launcher’s `TryExec` is executable. Strata retains this check and the immediate inotify refresh for desktop-file changes.

The parser now borrows fields from a read buffer shared across files in a scan. It builds the lookup table for the active locale once per scan, selects the best translation for each displayed field independently, and computes each application’s sort key once. The read buffer is dropped when the scan finishes. The intermediate build used the same parser and sorting improvements with a fresh read buffer for each file.

| Cumulative allocations across two idle scans | Previous | Borrowed fields and cached sort keys | With shared read buffer |
| --- | ---: | ---: | ---: |
| Application discovery and parsing¹ | 4,566,134 B | 1,409,292 B | 592,390 B |
| Entire shell process | 6,537,016 B | 3,338,431 B | 2,565,145 B |

¹ Sum of disjoint allocation owners in the applications module, including traversal. One full startup scan was excluded and the checkpoints spanned two reads of the marker. Each run used the actual nested Wayland compositor, a fixed clock and a 125% calendar on llvmpipe. All three runs stayed on frame 1. This measures cumulative allocation traffic. File contents and the parser’s borrowed fields live only for the current scan. A persistent parsed-entry cache would require additional state and invalidation for symlink targets, executable permission changes and user masks.

An isolated benchmark compiled the same Rust discovery routine at optimization level 2 for each build and scanned the same 110 desktop files with warm filesystem caches. Twenty-one visible applications passed filtering. Four paired runs alternated order on one CPU and measured 25 scans each. Complete application records and their ordering matched for each locale.

| Locale | Previous median CPU per scan | Updated median CPU per scan |
| --- | ---: | ---: |
| C.UTF-8 | 5.192 ms | 3.101 ms |
| fr_FR.UTF-8 | 5.300 ms | 3.190 ms |
| sr_RS.UTF-8@latin | 5.257 ms | 3.224 ms |

The running shell also exercised locale fallback, repeated localized keys, atomic replacement, a user entry masking and revealing a system entry, nested installation and removal, and two `TryExec` permission changes outside the watched application directories. The eight settled search results matched the preceding build in their reported names, identifiers, ordering and rendered RGB pixels. The six shell gallery views and seven virtual KMS captures also matched pixel for pixel, including all seven CRTC checksums. The benchmark covers discovery CPU. Physical GPU timing was outside this workload.

## Sleeping between overview updates

With the overview, application grid or search open, a maintenance poll previously dispatched a new scene about ten times per second. These idle evaluations produced no presentations. The shell now reuses the settled scene after it has processed input, refreshed the picker and checked surface commits. A minimized window visible in the picker participates in the same client revision check as a mapped window. This keeps service polling and client feedback active while letting the render worker sleep.

The following measurements used nested Weston, llvmpipe and a fixed panel clock. Each surface had three 2.5-second traced samples and three separate untraced CPU samples per build. CPU values are median milliseconds of render-thread CPU per second of elapsed time, from Linux thread scheduling counters.

| Idle view | Previous evaluations across 7.5 s | Updated evaluations | Previous render CPU | Updated render CPU |
| --- | ---: | ---: | ---: | ---: |
| Window picker, no clients | 75 | 0 | 4.676 | 0.000 |
| Applications | 75 | 0 | 2.132 | 0.000 |
| Search | 75 | 0 | 3.853 | 0.000 |

The renderer recorded zero scheduling slices across the nine updated untraced samples. Dispatch remained active. A mapped client with unchanged pixels received 151 callbacks across two 1.3-second samples with zero submissions. The same workload with visible damage received 32 callbacks and 32 submissions. The callback counts depend on host scheduling. A native virtual KMS search session also fell from 25 evaluations to zero over 2.5 seconds. Six clock changes or initial states matched in both the primary framebuffer and the CRTC checksum.

One replay minimized the only client and opened the picker. The updated shell performed zero render evaluations in the 1.25-second quiet interval. A subsequent commit from that minimized client changed a 73 × 73 pixel region of its preview and received a frame callback. The ten full-output captures matched across builds through minimization, the preview update, opening the grid, typing, backspacing, clearing the search and returning to the desktop. A separate eight-step replay compared results as desktop entries and executable permissions changed.

A debugger fixture suspended only the compositor’s dispatch thread for 1.45 seconds on overview entry and exit. The updated render worker submitted 20 and 24 animation frames during these pauses. Both settled outputs matched the preceding build. In search, enabling the wave blur pipeline produced nine autonomous presentations over a separate 1.2-second sample. Disabling it restored the original pixels and the render worker went idle again. These counts establish independent progress. Physical display latency and power were outside this measurement.

## Damage from live window previews

The previous build repainted the entire output when a preview changed in a settled overview. Strata now passes transformed surface damage to the retained stage. For an unrotated surface, a one-texel margin accounts for bilinear filtering. Rotated and flipped surfaces repaint their visible thumbnail on each new commit. A single-texel replay exposed stale edge pixels when applying the fine-grained path to a rotated, cropped viewport.

A 1280 × 720 nested Weston session measured the two builds on llvmpipe at 60 Hz with three available CPU cores. Each workload used fresh processes in reference, updated, updated, reference order and two 1.75-second samples per process. Each client submitted its next change after the compositor returned its frame callback. The table gives median scene damage, median render time and nearest-rank p95 for submitted frames in the measured intervals. Repaired pixel counts matched the scene damage in these nested workloads.

| Client and output scale | Initial buffer | Damaged pixels | Median render time (ms) | p95 render time (ms) | Callbacks/s |
| --- | --- | ---: | ---: | ---: | ---: |
| Maximized, 100% | 1280 × 688 | 921,600 → 961 | 46.56 → 1.11 | 66.49 → 1.98 | 12.0 → 58.8 |
| Maximized, two patches, 125% | 1024 × 544 | 921,600 → 1,653 | 43.35 → 1.26 | 95.90 → 2.22 | 12.3 → 59.7 |
| Floating, 175% | 320 × 180 | 921,600 → 961 | 38.68 → 1.07 | 54.82 → 2.51 | 14.0 → 59.4 |

With frame tracing disabled, median render-thread CPU per completed callback for the paired workload changed from 1.71 to 1.41 ms. Throughput changed from 12.1 to 58.8 callbacks/s. Median sampled process PSS was 156.4 and 156.6 MiB respectively. These CPU and frame costs describe software GLES.

The minimized-window replay changed a 73 × 73 region. It repaired 5,700 pixels including the sampling margin and rounding, down from 921,600. All ten navigation captures matched. The fractional viewporter and transform matrix matched all 110 full-output reference captures, including client-side decoration cropping. Static and restored overview blur also matched, and animated wave blur continued to submit frames between dispatches.

On a 1024 × 768 VKMS output, the six paired updates each damaged 11,552 stage pixels. The first scanout buffer required a full repair and the remaining five repaired 11,552 pixels apiece. The seven primary framebuffer captures and seven CRTC checksums matched across builds. DMA-BUF transfer and KMS state restoration succeeded on this virtual device. Physical GPU timing, bandwidth and power remain unmeasured for this change.

## Opaque regions in overlapping window previews

A real Wayland client rendered 72 pairs of subsurfaces into a window preview. Each translucent front surface marked its opaque interior. Each backing surface alternated between two colors in synchronized commits. Rendering the same buffers with the hints omitted supplied an independent pixel reference. The previous compositor sometimes rounded an opaque region over its neighbor and suppressed visible backing pixels. The rescale element now uses the actual device-pixel geometry and rounds its opaque boundaries inward.

| Output scale | Client width | Lower-surface inset | Most wrong RGB pixels in one frame, previous | Updated |
| ---: | ---: | ---: | ---: | ---: |
| 75.00% | 653 | 0 | 241 | 0 |
| 125.00% | 321 | 0 | 0 | 0 |
| 125.00% | 321 | 2 | 1 | 0 |
| 125.00% | 653 | 0 | 0 | 0 |
| 133.33% | 491 | 0 | 156 | 0 |
| 150.00% | 415 | 0 | 203 | 0 |
| 175.00% | 321 | 0 | 65 | 0 |
| 175.00% | 321 | 2 | 12 | 0 |
| 100.00% | 321 | 2 | 0 | 0 |
| 100.00% | 977 | 0 | 2,534 | 0 |
| 250.00% | 320 | 0 | 0 | 0 |
| 200.00% | 415 | 0 | 97 | 0 |

All 48 nested comparisons matched pixel for pixel. At 125%, one test changed exactly one visible pixel. Strata repaired 626 pixels when given the hint. At 100%, the same lower surfaces were fully hidden. The client received each frame callback and Strata submitted zero redraws for those three commits. A separate single-texel replay compared cropped, rotated and reflected viewports against the preceding sweep’s forced-full redraws. All 110 full-output images matched. Four additional 1024 × 768 VKMS captures at 150% matched the no-hint framebuffer and CRTC checksum, including two presentations of each color state.

The 250% comparison ran at 1920 × 1080. On the 1280 × 720 host, both builds allocate zero overview workspace at a logical height of 288 pixels. The client received no first frame callback in that build. The subsequent compact overview replay below covers this case.

The nested timing sweep alternated three builds or hint settings in forward and reverse order. Each fresh process ran two 1.75-second samples at 60 Hz using three CPUs and llvmpipe. The edge workload used a 415-pixel-wide client at 150%. The inset workload used a 321-pixel-wide client at 125%. Only anti-aliased boundary pixels could expose the inset background. Timings cover the entire shell with frame tracing enabled. Damage is the median over submitted frames.

| Workload | Compositor and hint | Damaged pixels | Median render (ms) | p95 render (ms) | Render-thread CPU (ms/callback) |
| --- | --- | ---: | ---: | ---: | ---: |
| Edge | Previous, hinted | 35,391 | 14.61 | 23.49 | 9.96 |
| Edge | Updated, hinted | 32,900 | 17.14 | 32.26 | 12.47 |
| Edge | Updated, no hint | 35,391 | 20.46 | 57.70 | 10.16 |
| Inset | Previous, hinted | — | — | — | 1.11 |
| Inset | Updated, hinted | 626 | 10.28 | 36.96 | 8.07 |
| Inset | Updated, no hint | 71,676 | 20.10 | 38.61 | 10.75 |

A smaller damaged area in the previous build could reflect missing visible pixels. Its timing is included to show that tradeoff. The two updated runs agree on pixels. Comparing their timings measures the effect of usable occlusion hints for this workload. Physical GPU time and power were outside the measurement.

## Overview at compact logical heights

At 1280 × 720 and 250% output scale, the previous layout needed 294 logical pixels of vertical space before it could allocate a workspace. Only 288 were available, and a visible client's first overview callback never arrived. The renderer, pointer, keyboard, app grid, dash, transitions and inspector now use the same logical allocations for the overview controls. Search counts a final 48-pixel row whenever it fits without its eight-pixel trailing gap.

A nested 1280 × 720 host tested nine output scales from 100% through 400%. All 36 comparisons of hinted and unhinted live client pixels matched. With a minimized 320 × 180 test client, the visible thumbnail measured 190 × 108 physical pixels at 250% and 100 × 56 at 400%. A commit changed the thumbnail in both cases. Clicking its content and selecting it by keyboard each restored the window to its desktop location. The real input replay also opened the grid from the dash, cleared a query with the pointer and launched an application by clicking its result.

Live scale changes on the same connection through 125%, 250%, 400%, 250% and 125% reproduced the earlier output when returning to each scale. The 250% and 400% states matched those from fresh compositor sessions. At regular heights, all eight reference grid captures and seven navigation captures matched the previous build. One search capture at 125% differed exclusively within the complete fifth result row.

At 250%, the standalone GTK4 Settings app also updated while its thumbnail was visible. A second invocation switched the running window from Appearance to Windows. The changed pixels stayed inside the thumbnail. Tab and Enter restored the window to the desktop.

Four further 250% captures on a 1024 × 768 VKMS output matched the no-hint reference in the primary framebuffer and in the virtual display's CRC. Both runs used DMA-BUF transfer and restored the original KMS state.

The nested timing replay changes two disjoint regions of a floating window and waits for the Wayland frame callback after each commit. Each configuration uses two fresh processes with two 1.75-second measurements each. The 125% runs reversed the order of the two builds. The frame trace was enabled, with three CPUs and software GLES on llvmpipe.

| Output scale | Build | Median damaged pixels | Median render (ms) | p95 render (ms) | Render-thread CPU (ms/callback) | Callbacks/s |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 125% | Previous | 11,552 | 1.88 | 4.61 | 1.43 | 59.4 |
| 125% | Updated | 11,552 | 1.73 | 3.63 | 1.23 | 59.7 |
| 250% | Updated | 2,926 | 1.41 | 4.38 | 1.30 | 59.0 |
| 400% | Updated | 861 | 1.24 | 2.45 | 1.16 | 59.7 |

The previous 250% configuration has no comparable frame cost because its thumbnail never appeared. These measurements cover nested software rendering and virtual KMS presentation. Physical GPU time and display latency remain unmeasured.

## Wayland callback latency and render queue time

On a 60 Hz nested output, a client can have several commits outstanding while Strata renders an earlier snapshot. The profiler now records every queued frame request and every callback the client receives. It also measures time spent waiting for the compositor's render thread separately from draw time. A timeout preserves the request numbers still outstanding and the completed measurement intervals.

These runs used a 1280 × 720 Weston host with llvmpipe, a floating Wayland client, 250% output scale and a three-CPU affinity mask. Each row combines two 1.25-second samples. In the burst workload the client issues seven commits, performing a Wayland round trip and waiting eight milliseconds between commits. Callback latency runs from queuing the commit to dispatching the callback in the client. Render queue time runs from sending the snapshot to starting it on the render thread.

| View and workload | Callbacks | Output submissions | Peak outstanding requests | p95 callback latency | p95 render queue |
| --- | ---: | ---: | ---: | ---: | ---: |
| Desktop, serial damage | 147 | 147 | 1 | 16.66 ms | 56 µs |
| Desktop, burst damage | 245 | 145 | 6 | 37.75 ms | 974 µs |
| Overview, burst damage | 245 | 145 | 4 | 28.56 ms | 175 µs |
| Overview, callback-only commits | 150 | 0 | 1 | 16.87 ms | 56 µs |
| Overview, idle | 0 | 0 | 0 | — | — |

In the overview burst, 100 consecutive callback pairs shared a server timestamp. All 245 requests received their callbacks in order. A separate run paused only the render thread for 224 ms. Dispatch continued accepting requests. The longest render queue wait was 221.79 ms and the longest client callback latency was 241.28 ms. After a 10.5-second pause the recording timed out with seven requests outstanding. Disconnecting the client during a second sample preserved the first sample and its 39 callbacks. Separate runs exercised 30, 144, 59.94 and 120 Hz announcements. An unknown-rate announcement retained 59.94 Hz.

For live frame tracing, the previous writer passed each formatted CSV field directly to the file. A syscall capture of 34 frame evaluations and a header counted 1,429 writes. Buffering the fields and flushing each complete row took 35 writes for 34 evaluations and a header. This keeps complete rows visible to live readers and costs one small buffer per active trace. The render mailbox takes an extra timestamp only when a frame trace opened successfully.

Four nested overview images matched the previous compositor. The standalone GTK4 Settings window changed panels in its live preview and returned to the desktop. All thirteen independent animation evaluations in that replay had an empty queue-time field. Their animation clock runs on the render thread. Physical scanout deadlines, GPU timing and power require separate hardware measurements.

Four 1024 × 768 virtual KMS captures at 250% scale matched the unhinted reference framebuffer and CRTC checksum. Both runs transferred a DMA-BUF and restored the original display state. The previous compact overview recording also reproduced its published timing report unchanged when read with the updated profiler.

## Retained surface coverage and fractional opacity

A mapped tree with 145 Wayland surfaces was recomputing visible areas and subtracting identical opaque-region lists on callback-only commits. The per-output tracker now compares each element's clipped rectangle and the opaque coverage in front of it. An unchanged prefix lets it reuse the previous visible pixel count. Pixel damage, surface IDs and framebuffer effects are still evaluated on the current frame. Retaining this geometry costs one rectangle and two machine words per tracked element plus a rectangle per contributing opaque region, subject to the capacity of the vectors. The cache also checks simple stacks, so the table includes a single-window control.

During the comparison, an ordinary desktop window with a valid opaque hint differed from the same window drawn without hints at 696 pixels at 125% and 11,397 pixels at 250%. Linear filtering was sampling across the edge of the hint. The corrected projection accounts for the contributing texel centers, including at cropped viewport boundaries. At the real texture edge the renderer can rely on GLES edge clamping.

The CPU replay uses a 1280 × 720 Weston host with llvmpipe, a three-CPU affinity mask, 125% scale and two 1.1-second samples in each of two fresh processes per build. The measurement order was previous, updated, updated, previous. The large client consists of 72 pairs of child surfaces and their root. The static case requests a callback on the root while retaining all buffers. The damage case changes the color of every lower surface. The scene column covers submitted and skipped evaluations. CPU is render-thread runtime per callback.

| Workload | Median scene time before → after (µs) | Render CPU before → after (ms/callback) | Callbacks/s before → after | Median shell PSS before → after (MiB) |
| --- | ---: | ---: | ---: | ---: |
| Desktop, callback only | 1027 → 228 | 1.268 → 0.285 | 59.3 → 59.8 | 143.0 → 143.4 |
| Overview, callback only | 762 → 328 | 0.929 → 0.421 | 59.8 → 59.7 | 156.2 → 156.2 |
| Desktop, changing pixels | 7125 → 7227 | 5.325 → 5.535 | 55.9 → 46.2 | 144.7 → 143.0 |
| Overview, changing pixels | 1335 → 853 | 15.023 → 14.820 | 25.8 → 27.5 | 158.9 → 159.9 |
| Single-surface overview, callback only | 49 → 49 | 0.107 → 0.100 | 59.7 → 59.8 | 153.9 → 153.9 |

For changing desktop pixels, the previous build's hints also suppressed part of the visible edge. Its median render-thread cost was 5.325 ms per callback. The updated build rendered the filtered edge at 5.535 ms per callback. Only the callback-only workloads isolate repeated visibility work with no output submissions. The pixel-mask replay separately verified 32,477 visible-area calculations over 1,024 changing stacks.

A separate desktop control disabled the upper surfaces’ opacity hints in both builds and changed the lower surfaces’ colors. Both builds blended the full filtered edge. Across four samples per build, median render-thread CPU changed from 5.448 to 5.683 ms per callback, and the callback rate changed from 45.7 to 42.3/s. Median damaged area was 144,330 pixels before and 144,330 after.

All 36 nested hint/no-hint image pairs matched. The nine-step replay covers shrinking an opacity hint, moving and restacking child surfaces, unmapping and remapping half of them, restoring the original arrangement, issuing a callback-only commit and then changing pixels. The desktop and overview were each tested at 125% and 250%. A separate viewport exposed the edge sampling directly by cropping each upper surface to its opaque texels. The previous 250% desktop differed at 25,038 pixels on the initial frame. All eight updated desktop and overview captures matched the unhinted crop. All 44 single-texel viewport captures matched a full-buffer redraw on the preceding compositor. The visibility replay kept a fully covered client asleep, woke its live switcher preview and resumed its callbacks after reveal. The four standalone GTK4 Settings images matched the preceding build.

Nine more images from the current 1024 × 768 virtual KMS primary at 250% matched the unhinted run and the active CRTC checksum. Both runs used DMA-BUF transfer and restored the original display state. These measurements cover software GLES and virtual presentation. Physical GPU timing, bandwidth and power remain unmeasured.

## Damage preparation for live Wayland previews

The overview, switcher, screen capture and lock-screen rendering paths pass one physical repaint rectangle to Smithay’s element drawing helper. The first visible element contributes the entire rectangle to the reported damage. Every later contribution is a subset. Previously the helper split the rectangle by the opaque coverage in front of every element and then merged the pieces again. The single-rectangle path now returns the rectangle directly when a visible element exists. It also reuses temporary rectangle storage and draws the saved elements in reverse stacking order. Multiple input rectangles retain the general damage merge.

A recording frame called the previous and current implementations on 1,024 generated stacks, covering empty, disjoint, touching and overlapping rectangles. The returned damage and every draw call matched, including its destination, element-local clips, color and order. In a separate 145-element synthetic stack with one repaint rectangle, allocator and reallocator calls inside the helper fell from 14,531 to 15. Cumulative requested bytes fell from 1,521,240 to 11,576. These counts exclude allocations by the recording frame.

The end-to-end timing workload uses 145 Wayland surfaces on a nested 1280 × 720 output at 125%. Each parent commit changes all 72 lower subsurfaces. The hinted variants mark the opaque centers of the upper surfaces. The single-window control changes two disjoint regions of a floating overview thumbnail. Each build ran in two fresh processes per workload, with two 1.5-second samples per process. Runs alternated previous, updated, updated, previous on three CPUs with Mesa llvmpipe. The stage timers measure elapsed time on submitted frames. CPU comes from the render thread’s scheduler runtime per completed callback.

| Workload | Median composition (ms), previous → updated | Median frame (ms) | p95 frame (ms) | Render CPU (ms/callback) | Callbacks/s | Shell PSS (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Overview, opaque hints | 20.28 → 18.86 | 23.80 → 23.58 | 64.86 → 44.13 | 15.316 → 7.603 | 23.6 → 24.5 | 160.0 → 159.6 |
| Overview, blended | 15.97 → 14.22 | 19.63 → 17.99 | 26.42 → 27.43 | 10.592 → 6.887 | 30.8 → 31.7 | 160.5 → 158.8 |
| Single floating preview | 0.49 → 0.53 | 1.67 → 1.78 | 3.74 → 4.26 | 1.201 → 1.351 | 58.7 → 59.1 | 153.8 → 154.7 |
| Desktop, opaque hints | 0.06 → 0.06 | 11.53 → 11.63 | 71.79 → 28.20 | 9.077 → 7.460 | 33.6 → 37.4 | 143.0 → 142.5 |
| Desktop, blended | 1.55 → 1.59 | 13.16 → 13.81 | 16.14 → 22.65 | 5.418 → 5.776 | 42.4 → 38.0 | 147.7 → 147.9 |

The 145-surface hinted overview spent about half as much render-thread CPU per callback. Its median frame time moved by 0.22 ms. In the blended overview median frame time improved by 1.64 ms, while its p95 increased by 1.01 ms. The single-window control stayed close to the 60 Hz host rate. Its median frame time increased by 0.11 ms and median process PSS increased by 0.93 MiB in these samples.

A separate candidate skipped clear-region subtraction behind a fully opaque background and filtered every foreground occluder against its element bounds. In its desktop replay, median CPU with opaque hints changed from 6.426 to 6.841 ms/callback and the blended control changed from 6.783 to 7.700. The final build uses the previous desktop damage tracker. Its desktop rows show the timing variation of that control path.

All 36 nested coverage captures at 125% and 250% matched the unhinted reference. Another 44 captures matched full-buffer redraws across ordinary, decorated, rotated and flipped window previews. The four GTK4 Settings captures matched, including remote panel activation in its live thumbnail and restoring the window to the desktop. The GLES regression separately exercised empty damage, damage outside all elements, occlusion and multiple clips.

On a 1024 × 768 VKMS output at 250%, the hinted and blended runs each reproduced all nine previous primary framebuffer images and active CRTC checksums. Both transferred DMA-BUFs and restored the original display state. Physical GPU frame time, bandwidth and energy remain unmeasured.

## Sparse updates in live window previews

Each partial pass sets a GLES scissor on the retained stage. The old picker and switcher still sent every visible client surface to GLES under each scissor. The compositor now tests the physical bounds of the preview elements first, preserving stacking order and the texture mapping of each intersecting surface. A full repaint goes directly through the existing draw path. The partial path builds a temporary list of references to the matching elements. The renderer releases the list after the draw.

A settled window switcher previously requested a full-output repaint whenever a client thumbnail changed. Individual thumbnails now contribute their tracked damage. A stacked notification can filter pixels from the switcher. That combination still requests a full update for client changes. The same full update applies when the picker and switcher are composited as separate preview layers.

The test client maps 72 pairs of subsurfaces and changes a rotating set of lower surfaces on each synchronized parent commit. The screenshot oracle resubmits all 72 lower buffers for each step with the same visible pixels. A separate GL interception run counts actual draw calls between sending the commit and capturing the settled output. The counts include the rest of the shell frame. Each row includes nine commits.

| Presentation | Median GL draws, previous → updated | Median damaged output pixels, previous → updated |
| --- | ---: | ---: |
| Overview, one cell at 125% | 150 → 8 | 684 → 684 |
| Overview, two cells at 175% | 150 → 16 | 315 → 315 |
| Window switcher, two cells at 125% | 151 → 16 | 921,600 → 189 |

The two-window switcher also ran while a notification appeared and was dismissed. At 125%, the banner was outside the switcher and each content change stayed local. At 250%, the banner overlapped the switcher. Each of the four client updates behind it repainted all 921,600 pixels. Closing it restored sparse repairs on the next update. All 50 updated captures of these sparse workloads matched the full-buffer oracle, as did the 50 preceding-build controls.

The timing runs use an independent 1280 × 720 nested Wayland session at 125% with software GLES on llvmpipe. These runs use the ordinary GLES library and the frame profiler. Each build runs in two fresh processes per workload with two 1.25-second samples per process and a three-CPU affinity mask. The measurement order is previous, updated, updated, previous. Render-thread CPU is scheduler runtime per completed client callback. Frame and composition durations are elapsed times on submitted frames.

| Overview workload | Median composition (ms), previous → updated | Median frame (ms) | p95 frame (ms) | Render CPU (ms/callback) | Callbacks/s | Shell PSS (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| One changed cell | 1.92 → 0.17 | 3.31 → 1.40 | 13.62 → 2.54 | 4.088 → 1.456 | 58.0 → 58.8 | 160.2 → 155.4 |
| Two changed cells | 3.34 → 0.27 | 4.81 → 1.85 | 14.63 → 2.49 | 5.254 → 1.552 | 58.2 → 59.8 | 159.5 → 156.1 |
| All 72 cells | 11.96 → 12.27 | 15.23 → 15.55 | 26.04 → 20.39 | 5.862 → 5.870 | 37.8 → 36.0 | 159.2 → 159.3 |
| Single floating window, two dirty regions | 0.55 → 0.49 | 1.72 → 1.59 | 3.09 → 2.27 | 1.243 → 1.103 | 59.5 → 59.8 | 154.4 → 154.5 |

A separate callback-only replay using the same 145-surface client delivered 102 callbacks across two intervals with zero output submissions.

Another 84 nested screenshots covered moving, restacking, unmapping, fractional sampling, transformed viewports and a real GTK4/libadwaita/Relm4 Settings window. A GLES readback test compared three disjoint scissors over patterned, translucent textures at four scales and three transforms. On a 1024 × 768 VKMS output at 250%, nine sparse captures matched the preceding compositor’s full-buffer replay in the primary framebuffer and CRTC checksum. Both runs used DMA-BUF transfer and restored the display state. Physical GPU time and power remain unmeasured.

### Switcher badge clipping and keyboard-driven profiling

The window switcher shares packed icon textures across its thumbnail cells. A GLES trace at 125% showed each repair scissor submitting the entire badge page, including icons over unchanged windows. The render worker now tests the actual placements when preparing a page and filters its iterator for each scissor. Submitting a partially covered icon keeps its original texture coordinates and paint order. This adds rectangle comparisons per page and scissor. It uses the renderer’s existing vertex storage and requires no secondary list of visible instances.

| Switcher workload at 125% | Build | Submitted frames | Median frame ms | p95 frame ms | Render-thread CPU ms/callback | Process CPU ms/callback | Median PSS KiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Two moving cells | Previous | 705 | 1.893 | 3.921 | 2.016 | 3.303 | 158,143 |
| Two moving cells | Clipped badges | 717 | 1.887 | 2.711 | 1.776 | 2.975 | 157,940 |
| All 72 lower cells | Previous | 658 | 8.027 | 17.634 | 5.230 | 11.319 | 160,076 |
| All 72 lower cells | Clipped badges | 690 | 7.845 | 12.241 | 4.852 | 10.504 | 160,324 |

Each row combines four three-second samples across two launches with a static cover window, a 145-surface Wayland client and an actual held-modifier switcher gesture. Both builds ran in alternating order on the same three CPUs with a single llvmpipe worker. Frame duration measures wall time through submission. CPU time comes from the Linux thread scheduler. The sparse median differed by 0.006 ms and PSS varied by less than 0.25 MiB between builds in either workload. The trace shows exactly which draw calls were removed. Timing and tail latency also depend on host scheduling.

Across nine sparse commits, the old renderer issued 11 badge draws for 22 placements. The new renderer issued zero. Dense commits still needed nine badge draws, but submitted nine placements instead of 18. The same counts held in the replay that posted and dismissed a notification during the gesture.

All 40 full-frame sparse/dense captures matched both the previous compositor and a full-client-repaint reference. Six GTK applications at 175% contributed another eight reference captures. The normal GLES batch and the forced shader fallback matched each of those eight images, including selection changes, the incoming banner and dismissal. The switcher inspector reported the focused window seen on screen. A grouped two-window GTK app also exercised focus into, across and back out of the member row. The live 250% Settings test followed a remote panel request through the existing Relm4 window. The EGL sprite tests cover ordered alpha blending, sparse scissors, shader overrides and rendering without instancing.

The Linux VKMS guest matched the nine saved full-repaint CRTC checksums in the 250% overview. Its GLES atlas test, DMA-BUF import cleanup, primary/overlay writeback and display-state restoration checks passed. The guest rendered through software. Physical GPU and monitor timing remain unmeasured here.

### Pricing page-flip waits in the adaptive output queue

The native renderer previously counted a normal vblank wait toward the work needed to produce the frame. The revised scheduler tracks render-worker time and the wait for the current atomic commit separately. It allows up to one submitted-mode period of KMS wait before charging any excess to the frame. The existing eight-completion recovery period dampens changes in queue capacity. This approach keeps expensive rendering and long driver stalls eligible for lookahead without adding a second scene slot solely because a cheap frame waited for scanout. It adds one monotonic timing interval on the synchronous unprofiled KMS composition path.

| Mixed-rate VKMS client workload | Build | Confirmed flips | Callback median / p95 ms | Process CPU ms/callback | PSS MiB |
| --- | --- | ---: | ---: | ---: | ---: |
| 30 sparse paints | Previous | 30 | 53.12 / 111.28 | 95.33 | 148.05 |
| 30 sparse paints | Revised | 30 | 57.66 / 76.39 | 118.00 | 147.99 |
| 30 callback-only commits | Previous | 0 | 17.29 / 19.62 | 4.33 | 151.34 |
| 30 callback-only commits | Revised | 0 | 17.30 / 18.73 | 3.67 | 151.25 |
| 30 bursts of seven | Previous | 60 | 2310.36 / 2850.93 | 714.33 | 151.35 |
| 30 bursts of seven | Revised | 60 | 2487.95 / 4119.91 | 850.14 | 151.25 |

Both virtual CRTCs drove 800 × 600 modes. Their DRM sequence counters and timestamps measured 56.250 and 60.317 Hz. The logical mirror group advertised 56.250 Hz. Its p95 skew between controllers for one atomic commit was 12.98 ms. The scheduler used the logical group’s period for every snapshot.

The revised mixed-rate recording contained 172 completed dispatch snapshots, including the plane-validation workload. Of those, 111 waited for a KMS event. Median work was 43.76 ms and the median nonzero flip wait was 11.22 ms. Replaying the same observations under the previous full-wait rule would have admitted an extra snapshot on 0 additional completions. With the revised rule, 104 completions crossed the work budget and a further 0 crossed it after excess wait. Queue capacity is an admission limit. Only 64 completions actually had a successor pending.

The prepainted direct-scanout replay isolated 112 fullscreen client updates without repainting the producer buffers. The backend alternated exactly two DMA-BUFs. Across the session, 17 observations that exceeded one period including all waits fit the revised budget. Counting all wait would have opened the second slot on 77 additional completions. Six pairs of actual output images reproduced both known source patterns.

The emulated producer burst had higher p95 callback latency and CPU per callback in the revised run. The queue replay measures the admission decisions directly. The timing table also includes software rendering, guest scheduling and host contention, and supplies a single sample per workload and build.

The three workloads matched both CRTCs’ framebuffer CRCs across builds, including the 210 ordered burst callbacks. Callback-only commits caused zero page flips. The native replay also checked 12 stages of direct scanout, overlay assignment and GLES fallback against both controllers’ independent CRCs. In the separate single-output run, Virtual-2 used 60.317 Hz while Virtual-1 kept its original plane and framebuffer. Both displays returned to their original state. A separate live toggle exercised the software-readback backend and the queue profiler with KMS frame tracing disabled.

The nested switcher replay exercised 30, 144, 59.94 and 120 Hz, including a zero-rate host announcement. It completed 273 measured callbacks. Nested EGL submission stays in the work measurement. A lock replay withheld the pending client callback until unlock. Strata Settings still handled remote panel changes when the profiler could not open an existing trace file.

Timings come from one Linux 7.3.6 VKMS recording per compared build in QEMU TCG with llvmpipe. Guest CPU ticks cover all compositor threads and PSS was sampled after each workload. Physical GPU latency and memory effects remain unmeasured. The native desktop still offers one independently scheduled logical output, including when it drives several mirrored connectors.

### Preparing the next frame between mirrored page flips

On a logical output spanning multiple DRM controllers, the first readable page-flip event used to suppress preparation of the next queued frame. The render worker now reads available events and passes the confirmations to the presentation thread. It can prepare the successor while the remaining controllers flip. Once the group has completed, the same event collection lets the renderer retire it immediately. Capturing and passing these events reuses the existing mirror-event vector. A partially readable group incurs another nonblocking poll.

Two 800 × 600 VKMS monitors ran at 56.250 and 60.317 Hz. In a targeted kernel replay, the first readable event left one controller outstanding in **62 of 64 commits**. Every commit finished on both controllers, including after moving the collected events to another thread. Both monitors recovered their original plane state.

Two ordinary shell runs used the Wayland profiling client through native DRM presentation. The first recorded 3 partial probes, with 3 overlapping the last controller for a total of 20.33 ms. The repeat recorded 0 partial probes, with 0 overlapping the last controller for a total of 0.00 ms. The overlap is bounded by the later kernel timestamp and the duration spent preparing the next scene.

| Mixed-refresh run | Sparse callback p95 ms | Burst callback p95 ms | Burst CPU ms/callback | Burst PSS MiB |
| --- | ---: | ---: | ---: | ---: |
| Previous | 654.12 | 2756.23 | 706.67 | 152.33 |
| Revised, first boot | 544.52 | 6141.17 | 1253.81 | 135.55 |
| Revised, repeat boot | 621.45 | 2645.23 | 738.21 | 151.19 |

Each run measured 12 sparse paints, 12 callback-only commits and 12 batches of seven client updates. All 84 burst callbacks arrived in order. The sparse and callback-only workloads produced 12 and zero flips respectively. Both revised builds reproduced the previous framebuffer on each controller. All 12 additional DMA-BUF stages in each revised mirror run matched the independent scene reference and both kernel CRCs, including overlay promotion and GLES fallback. A single-monitor control retained the unselected controller’s original state.

A further native session forced the presentation worker to fail to start, used the software readback path and disabled KMS frame tracing. The synchronous reader completed burst frames, both mirrors matched, and the live dynamic-buffering switch changed the admission limit. A nested Weston replay completed 266 measured callbacks across 30, 144, 59.94 and 120 Hz, including a host announcement with an unspecified rate.

One additional repeat of the final binary stopped producing guest checkpoints after the callback-only workload. We stopped that VM after more than six minutes with no further output. The identical binary completed an instrumented rerun. The cause of the stall remains undetermined.

These timings are individual recordings on Linux 7.3.6 VKMS, QEMU TCG and llvmpipe. Other host work overlapped parts of the recordings. They establish the duration of overlapped preparation under these conditions. Burst latency varied substantially, and physical GPU latency, power and independent extended outputs remain open.

### Retaining client damage across burst commits

A client painted two alternating 60 × 60 patches on an 800 × 568 window. While the renderer was composing a previous snapshot, the client could queue enough commits to exhaust its four-entry damage history. The following frame then repainted the entire window. We compared four, eight and sixteen entries before choosing sixteen for Wayland surfaces. Shell raster journals retain their original depth.

These two builds ran in the same Linux 7.3.6 VKMS guest with two mirrored outputs at 56.250 and 60.317 Hz, using GLES, DMA-BUF scanout buffers, QEMU TCG and llvmpipe. Each row covers the indicated number of callbacks after the initial paint. The CPU column measures total shell process CPU from request to acknowledgement. Callback p95 uses the client's monotonic clock. Damage and repair are summed per submitted frame across the workload.

| Build | Commits per batch | Callbacks | Flips | Full client repaints | Changed pixels | Slot repair pixels | CPU ms/callback | Callback p95 ms | Median PSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Previous | 1 | 4 | 4 | 0 | 14,400 | 501,600 | 340.00 | 593.36 | 131.42 |
| Revised | 1 | 4 | 4 | 0 | 14,400 | 501,600 | 362.50 | 640.81 | 148.13 |
| Previous | 7 | 56 | 16 | 8 | 3,664,000 | 7,296,000 | 765.00 | 3142.54 | 134.79 |
| Revised | 7 | 56 | 35 | 0 | 165,600 | 724,800 | 79.64 | 567.81 | 149.96 |
| Previous | 17 | 51 | 6 | 3 | 1,374,000 | 2,752,000 | 333.14 | 3153.45 | 136.53 |
| Revised | 17 | 51 | 24 | 0 | 133,200 | 645,600 | 64.12 | 589.45 | 149.97 |
| Previous | 33 | 66 | 6 | 4 | 1,824,800 | 2,752,000 | 324.85 | 5355.29 | 136.57 |
| Revised | 33 | 66 | 21 | 1 | 580,400 | 1,518,400 | 118.64 | 2959.16 | 150.16 |
| Previous | 7 (strips) | 28 | 8 | 4 | 1,832,000 | 3,660,800 | 738.57 | 2675.58 | 136.56 |
| Revised | 7 (strips) | 28 | 8 | 0 | 563,340 | 1,454,325 | 232.14 | 1040.04 | 150.21 |

The eight-entry prototype avoided full repaints on seven-commit bursts. In two runs it repainted the entire client on every seventeen-commit batch. Both runs of the first sixteen-entry prototype kept all five seventeen-commit batches partial. The thirty-three-commit workload exercises expiry when render snapshots fall more than sixteen damage-bearing commits behind. The strips workload draws the same pixels with twelve rectangles per patch. Intermediate commit grouping and the number of flips vary with scheduling. In the seven-commit run, fewer pixels needed repair even while flips increased from 16 to 35. Splitting the same patches into strips still expanded the submitted damage. The single-commit control showed slightly higher CPU and latency, and median process PSS was about 15 MiB higher in the revised burst run. The isolated journal savings do not establish a process-wide memory reduction.

The allocator example measures requested heap bytes directly, including ring metadata. An unused Wayland surface renderer state went from 1,104 to 48 bytes. A full journal with one rectangle per commit went from 2,160 bytes for four entries to 1,328 bytes for sixteen. Updating that journal with a reader holding the previous snapshot requested 3,280 and 1,328 bytes respectively. An update with sole ownership of the filled sparse journal now allocates zero bytes.

With sixteen rectangles per commit and an outstanding reader, the first sixteen-entry prototype made 20 allocation requests totalling 5,680 bytes per update. Sharing immutable overflow lists reduced this to five requests and 1,984 bytes. This adds a cost on the sole-owner fragmented path, from two requests and 384 bytes to three and 656. A full sixteen-entry fragmented journal retains 5,680 bytes, compared with 2,160 for the original four-entry one.

Independent replay checked 304 output captures across all variants. It compared every client pixel to the drawing recipe, compared the complete panel to a fixed reference, checked the kernel CRC on each monitor at capture, and verified 1165 ordered native callbacks and restoration of the original KMS state. A separate nested switcher replay at 125% scale delivered 282 measured callbacks through 30, 144, 59.94 and 120 Hz host changes, including an unspecified rate between the final two announcements.

An earlier baseline VM stopped acknowledging the first seven-commit batch. Two stack samples ninety seconds apart put the harness in the acknowledgement wait. The original cause remains unresolved. A forced partial-line failure in nested Weston verified that the new profiler times out and preserves live shell and client thread diagnostics. VM timings include software rendering, emulation and overlapping host work. Physical GPU latency, memory bandwidth and power still require hardware measurements.

### Fragmented patches and fractional surface damage

A client alternated two 60 × 60 updates several hundred pixels apart on an 800 × 600 desktop. It described each patch either as one rectangle or as twelve abutting strips. When a frame contained strips from both patches, the eight-entry output damage set could overflow and repaint much of the intervening space. Strata now joins rectangles sharing a complete edge before applying the limit. It retains separate entries for partially shared edges, corners and gaps. The collector uses the same region set for visible damage, composition clips and buffer repair.

The table covers eight batches of seven strip commits at integer scale. Each batch waited for all seven frame callbacks and captured both monitors. Source damage is summed across flips, so a build that presents more intermediate updates can count the same patch more often. Maximum damage per flip shows whether the blank area between the patches was repainted.

| Build and recording | Flips | Changed pixels | Maximum per flip | Slot repair pixels | CPU ms/callback | Callback p95 ms | Median process PSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Previous, first boot | 18 | 1,267,515 | 137,235 | 2,706,900 | 273.93 | 1178.43 | 151.77 |
| Edge joining, first boot | 33 | 180,000 | 7,200 | 710,400 | 78.57 | 615.11 | 135.05 |
| Previous, second boot | 19 | 1,404,750 | 137,235 | 2,844,135 | 505.89 | 3454.40 | 134.74 |
| Edge joining and sample footprint, second boot | 30 | 169,200 | 7,200 | 688,800 | 84.29 | 753.66 | 151.57 |
| Final build, separate boot | 32 | 180,000 | 7,200 | 703,200 | 91.43 | 749.17 | 151.71 |

Each recording also includes single-commit and unfragmented controls. The tests used Linux 7.3.6 VKMS, two mirrored CRTCs at 56.250 and 60.317 Hz, QEMU TCG and llvmpipe. CPU is total process time between request and acknowledgement. Other host work overlapped these VMs. Differences in timing and PSS between boots cannot isolate allocator or GPU performance. The raw traces, measured intervals, callback events, framebuffer captures and kernel CRCs are included in the evidence.

The full-buffer reference also exposed a correctness issue. At 125% desktop scale, damage limited to either a whole patch or its twelve strips missed 456 output pixels when the two colored squares appeared. Their interpolated edges sampled the changed texels outside the projected rectangle. Expanding the damage by one source texel before projection removed the discrepancy. Integer-aligned one-to-one surfaces keep their original damage.

A second client magnified a fractional crop of a 25 × 19 gradient into a 315 × 183 logical surface. It changed ten individual texels, including texels near crop edges. Expanding the source region alone left channel rounding differences on magnified gradients and stale texels under quarter turns. For fractional source crops and transforms that swap buffer axes, the final implementation reconstructs the visible surface on a changed commit. This trades redraw area for agreement with a full repaint. Repeated evaluations of the same commit return empty damage.

The verifier checked 308 native output captures and 584 ordered native callbacks. Both virtual monitors reproduced the expected client pixels and each session restored the prior KMS state. At 125% native output scale, the previous binary repainted the complete client buffer as the independent reference. The final build's four serial updates and two seven-commit batches matched that reference on both heads. Nested desktop and overview captures matched full repaints through appearance and removal at 125% and 175%. All 88 final transformed desktop captures matched their full-buffer references pixel for pixel, including the initial frames and ten one-texel updates in each orientation. Physical GPU bandwidth, presentation latency and power were outside this software-rendered measurement.

### Mapping cropped client damage onto the output pixel grid

The previous build repainted the visible surface when its buffer axes were swapped. The fractional crop path also repainted after commits wholly outside the viewport. We compared that build, a prototype limited to swapped axes, and a version that handles all eight Wayland transforms on a one-to-one pixel grid. The general version also removes damage expansion caused by converting a single texel through rounded logical coordinates on ordinary fractionally scaled windows.

The client used a 416 × 336 SHM buffer, a 300 × 200 source viewport, a 240 × 160 logical destination, and a 125% output scale. The cropped source either started at integral coordinates or included a fractional offset. The fixture changed one texel per commit, alternating between locations inside and outside the visible source. The two builds ran in the same VKMS guest with a single emulated CPU and the same precise client requests. Each row includes six updates after the initial presentation.

| Buffer transform and crop | Build | Reported damage in pixels | Slot repair pixels | Flips | CPU ms/update | Paint acknowledgement p95 ms | Median PSS MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Normal, integral | Previous | 27 | 480,042 | 4 | 236.67 | 1368.69 | 147.78 |
| Normal, integral | Revised | 4 | 480,006 | 4 | 198.33 | 1138.79 | 130.00 |
| 90°, integral | Previous | 360,000 | 780,000 | 6 | 825.00 | 1591.67 | 148.41 |
| 90°, integral | Revised | 2 | 480,002 | 2 | 215.00 | 1259.77 | 130.65 |
| Reflected 90°, integral | Previous | 360,000 | 780,000 | 6 | 763.33 | 1487.73 | 148.41 |
| Reflected 90°, integral | Revised | 2 | 480,002 | 2 | 218.33 | 1292.01 | 131.18 |
| Reflected 270°, integral | Previous | 360,000 | 780,000 | 6 | 735.00 | 1623.43 | 148.42 |
| Reflected 270°, integral | Revised | 4 | 480,006 | 4 | 200.00 | 1125.73 | 131.19 |
| 90°, fractional | Previous | 360,000 | 780,000 | 6 | 755.00 | 1453.75 | 148.41 |
| 90°, fractional | Revised | 120,000 | 540,000 | 2 | 323.33 | 1408.97 | 131.18 |

Across all eight transforms in nested Weston, the same 80 integral-crop updates covered 2,400,173 reported pixels on the previous build and 38 on the revised build. The renderer submitted 38 frames and delivered the other 42 callbacks without submitting a frame. The reference repainted the complete client buffer on every paint. On the revised build the number of changed pixels reported for each of these updates equaled the number of pixels that actually differed between successive full-repaint captures.

For the submitted frames in this nested workload, the previous build recorded median / p95 render times of 4.26 / 28.15 ms and the revised build recorded 5.50 / 75.95 ms. These are wall-clock intervals through host submission on llvmpipe. Each distribution includes the frames its own build submitted.

A second timing run used one Weston host, one llvmpipe worker and the same three eligible CPUs for all eight fresh shell processes. Build order was previous–revised–revised–previous, then revised–previous–previous–revised. After ten warm-up paints, each run measured 80 rotated, integral-crop edits spaced by at least 25 ms. The table takes the median of four runs per build. Process CPU includes the dispatch and renderer threads. Render wall time sums submitted frames and divides by all 80 edits. Client latency is measured from paint preparation through Wayland frame callback delivery. Each final screenshot matched the independent full-repaint reference.

| Build | Submissions per 80 edits | CPU ms/edit | Submitted render ms/edit | Client callback p95 ms | Median PSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Previous | 80 | 3.88 | 2.87 | 5.89 | 100.25 |
| Revised | 24 | 1.56 | 0.72 | 6.61 | 100.35 |

In this rotated-window replay CPU per edit fell by 59.7%. Callback p95 rose by 0.73 ms. We kept the change for the reduction in verified repaint area and CPU cost. The timing data do not establish a callback-latency improvement.

The renderer intersects known buffer damage with the actual source passed to GLES. When each texel maps to one physical pixel, its two transformed corners determine the output rectangle. The search borrows slices from the retained commit history. It can stop at the first relevant change on the conservative path. An expired history requests a whole-surface repaint. Fractional crops and resampled quarter turns still repaint the visible surface when a change intersects the source or its one-texel sampling border. Keeping that path preserves interpolation at the edges of highly magnified crops.

The viewport-pan replay changed texels outside the crop, panned the existing attachment, restored the previous viewport, then requested a callback with no damage. The desktop and overview matched the full-buffer reference at every step. The restored image matched its pre-pan capture and the final callback submitted zero frames. A socket-backed Rust test checks the exact position and size of an asymmetric damaged rectangle under each transform. The standalone GTK4/libadwaita/Relm4 Settings app used its Wayland OpenGL renderer at 125%. Both builds produced identical full-screen captures for the empty overview, the Appearance and Windows previews, the restored Windows window and the reopened Appearance page.

At 175%, a second fixture magnified a 25 × 19 texture with a fractional crop through all eight transforms. It changed individual texels along the sampling border. The collection took two host readbacks 120 ms apart after a 400 ms settle interval for each update. The checker compared the settled images against full repaint. Two earlier samples taken 90 ms after the client receipt showed the previous image, once on each build. A client frame callback can arrive before the parent compositor has scanned out the new nested window.

The evidence verifier reconstructed 874 nested screenshots from lossless PNG regions and verified 224 complete 800 × 600 VKMS framebuffer captures. Native GLES presented the SHM client via a scanout DMA-BUF. The mirrored controllers ran at 56.250 and 60.317 Hz. The workload checked kernel CRCs for both and restored the original KMS state. A separate three-CPU guest, with one measurement thread and no other running KMS guests, compared the revised build with forced whole-buffer repaints. Two earlier three-CPU trials were interrupted. The guest kernel reported a soft lockup in a client task in the prototype trial. At 15 and 40 seconds the dispatch thread was in `__vm_munmap`, the render worker had the same user CPU tick count and the client was still waiting in poll. The locked guest could export only its serial console. In the other trial the Python measurement process exited with signal 11 during a timed thread dump. The console and available traces are included. The cause of the multi-CPU failures remains unresolved. Neither interrupted trial contributed to the table.

CPU and acknowledgement measurements are from Linux 7.3.6 VKMS, QEMU TCG and llvmpipe. Other host work overlapped the runs. The pixel counts measure the renderer's chosen update area. Physical GPU performance, latency and power require separate hardware measurements.

### Retaining applied window trees across the render handoff

A Wayland SHM client reused one gradient attachment at 125% output scale. It exercised the eight buffer transforms and two buffer scales, then returned to the initial state. A separate run attached a complete image at each step. On the previous compositor nine consecutive desktop and overview captures stayed at the original mapping. With the captured-tree renderer all eleven frames in each view matched the full-attachment reference. A socket-backed GLES test also renders the old, new and old snapshots in sequence after the client replaces and destroys both surfaces. This covers a dispatch/render interleaving independently of host scheduling.

A nested popup placement test matched all eleven reference captures in each view. Ten window switcher captures matched whole-surface repaint. Six workspace captures covered two held swipe positions, a client update, cancellation and the desktop after the callback. Five full-screen GTK4/libadwaita Settings captures matched across builds with GskGLRenderer on Wayland. In a private lock session, destroying a child role cleared its 4,800 visible pixels. Destroying the lock root restored the same black frame as initial lock confirmation.

The timing workload used a rotated SHM window, one llvmpipe worker, three eligible CPUs and four fresh processes per build in ABBA BAAB order. After ten warm-up edits, each process received 80 single-texel edits. Times below are medians of the four per-process measurements. Submitted render time is the sum over submitted frames divided by all 80 edits.

| Build | Submissions / damage pixels per 80 edits | CPU ms/edit | Submitted render ms/edit | Client callback p95 ms | PSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Previous | 24 / 24 | 1.31 | 0.55 | 6.44 | 100.83 |
| Captured client trees | 24 / 24 | 1.13 | 0.54 | 5.00 | 100.81 |

Both builds ended on identical RGB images. This workload exercises the normal matching-generation texture cache. Frequent superseded attachments can require more full imports and buffer retention. The SHM churn measurements below cover overlapping generations and bursts from a single client. Multi-client peak retention remains unmeasured.

The final native run used Linux 7.3.6 VKMS with three QEMU TCG vCPUs. Strata composed through GLES to a scanout DMA-BUF, mirrored to two controllers at 56.250 and 60.317 Hz. All 44 RGB framebuffer readbacks matched their kernel CRCs. State-only updates matched the full-attachment reference on both controllers and the original KMS state was restored. An earlier one-vCPU guest running an intermediate build stopped producing console output at the third revised update for over three minutes. Its host thread sample and serial log are in the evidence bundle. The cause is unresolved. Physical GPU timing, VRR and power were outside these virtual runs.

### SHM texture ownership under client churn

A SHM client committed 32 distinct 640 × 360 ARGB8888 buffers, changing one texel per commit after the initial frame. The renderer held one already prepared texture across two later commits and deferred importing the middle attachment. Before the fix, reading the first texture returned a pixel from the third buffer. The regression test now checks every texel of all three versions. It also checks that successive unshared imports reuse their GL texture name.

Five fresh processes ran the socket/GLES regression using one llvmpipe worker. Median preparation time across the per-process medians was 29.8 µs for unshared sparse updates, 0.69 ms for an update with a live reader, and 0.73 ms for a deferred superseded attachment. The timer surrounds element preparation. GPU readbacks and pixel checks follow it. A separate GL trace recorded 15 one-texel updates and 17 whole uploads, including the initial attachment. The median peak RSS of the test process was 128.9 MiB, including its client, GLES device and readback buffers.

A second client alternated XRGB8888 and translucent ARGB8888 buffers at the same dimensions. A reference client encoded both appearances using ARGB8888. The previous renderer reused the opaque texture metadata and missed all five translucent states on each of the desktop and overview. The revised renderer matched all eleven frames in both views. Five GTK4 Settings captures also matched their previous images using GskGLRenderer on Wayland.

A burst workload sent 70 new attachments in ten groups to a floating window at 125% output scale. The revised desktop and overview each matched all eleven full-repaint captures and delivered all 71 callbacks, including the initial frame. Releasing expired overview preview handles before preparing the next scene reduced full client uploads from 48 to 4. The corresponding GL calls supplied 11,145,600 and 1,929,600 bytes of client pixels. Genuine readers still require independent storage. Uploading a complete buffer in that case avoids copying every incoming client image or adding a GPU blit and fence to every update.

A timing replay opened the overview, warmed up with two seven-commit bursts, then measured twelve more bursts. Build order was ABBA BAAB with one llvmpipe worker on the same three eligible CPUs. The table uses medians from four fresh processes per implementation. CPU covers the entire shell. Submitted render time is divided by all 84 measured callbacks. Each latency sample spans client preparation to its Wayland callback. The captured final images matched across all eight processes.

| Overview build | CPU ms/callback | Submitted render ms/callback | Callback p95 ms | PSS MiB |
| --- | ---: | ---: | ---: | ---: |
| Retained preview handles | 1.96 | 1.36 | 28.27 | 117.44 |
| Release finished preview handles | 2.02 | 1.45 | 27.33 | 115.27 |

Releasing finished previews reduced upload volume by 82.7% in the GL trace and median PSS by 2.17 MiB in the timing run. CPU time and submitted render time rose slightly on llvmpipe. We kept the change for the lower transfer volume and texture retention. The measured CPU result does not establish a speedup.

The final native alpha-format replay used Linux 7.3.6 VKMS with two vCPUs under single-threaded QEMU TCG. A disabled GNOME background originally tried to decode the bundled wallpaper before filling a viewport-sized image with black. The minimal guest lacked that image loader and the session exited at its first frame. Strata now supplies a single opaque black texel for this mode. Both solid-background arms use the fixed shell, so the client encoding is the only variable. All 44 800 × 600 readbacks matched the kernel CRCs, both mirrored controllers and the constant-format reference. With the default wallpaper, every client pixel and all 44 kernel CRC checks passed. Two static wallpaper pixels outside the window differed by one green level between the processes. The exact full-output comparison used the GNOME solid black background to isolate alpha compositing. The controllers ran at 56.250 and 60.317 Hz and the initial KMS state was restored. An earlier three-vCPU run of this workload stopped printing after the last reference frame. The guest had produced no new console output for 121 seconds when the host ended that trial. Its cause remains unresolved. These timings and upload counts come from software rendering. Physical GPU latency, power and VRR require hardware validation.

### Deferring imports for fully covered client windows

A floating Wayland SHM client changed two 60 × 60 patches while a maximized window covered it. Both compositor builds kept the screen unchanged. The previous GLES cache uploaded every covered edit. The revised compositor issued zero uploads for the lower client during the nine-commit interval. On reveal it uploaded the two changed patches, a total of 7,200 pixels. A longer replay exceeded the 16-commit history. After 29 hidden edits the renderer refreshed the full 320 × 180 buffer once.

Additional cases moved an opaque subsurface, made the front buffer translucent, and left a single-pixel slit between two opaque regions. A client repaint changed exactly 60 pixels through the slit. An xdg_popup and its nested child remained visible beyond a covered parent. Another client requested a frame callback while covered. The callback stayed pending during the observation and arrived after reveal. The recordings include 70 matching pairs of full-output captures, including switcher previews, a held workspace swipe and five GTK4 Settings views at 125% scale.

Eight fresh shell processes measured full-buffer damage from a maximized client. Each run sent five warm-up commits and two measured intervals of 48 edits, the first behind an opaque window and the second behind a translucent window. Each commit used a Wayland round trip, with 22 ms between edits. Affinity covered three CPUs and llvmpipe used one worker. The GL call logger was disabled during timing. The table gives medians of four runs per build in ABBA BAAB order. Shell CPU sums Linux scheduling times for threads present at both interval boundaries. Evaluation time includes traced submissions and skips, divided by all client edits.

| Build | Front window | Shell CPU ms/edit | Render thread CPU ms/edit | Render evaluation ms/edit | PSS MiB |
| --- | --- | ---: | ---: | ---: | ---: |
| Previous | Opaque | 1.48 | 0.64 | 0.58 | 110.91 |
| Previous | Translucent | 26.68 | 1.51 | 27.25 | 120.22 |
| Visibility before import | Opaque | 0.78 | 0.13 | 0.06 | 106.51 |
| Visibility before import | Translucent | 26.23 | 1.75 | 27.15 | 119.02 |

Covered shell CPU fell 47.3% in this workload. Neither build submitted a frame during the covered interval. With the translucent window the lower client still had to be imported. Its render-thread CPU rose from 1.51 to 1.75 ms/edit. Both builds converged to the same visible output, with different counts of coalesced submissions. The measurements support applying the early check to stationary stacks of at least two windows.

The Linux 7.3.6 VKMS replay used two emulated CPUs and disabled framebuffer console emulation before configuring both virtual controllers. It mirrored 800 × 600 GLES output through a scanout DMA-BUF at 56.250 and 60.317 Hz. Both arms restored the original display configuration. All 32 framebuffer readbacks matched the kernel CRCs and their reference images. No page flip occurred during either covered interval. An earlier collection read the initial framebuffer after a protocol round trip and captured the empty desktop on one run. The final collector waits for the initially visible client's frame callback before sampling and uses round trips for subsequent hidden edits. The evidence includes the early capture. Physical GPU performance, power consumption and VRR remain unmeasured.

### Rendering only presented notification changes

Low-urgency messages enter Quick Settings history without displaying a banner. Previously their arrival invalidated the shell raster even with history closed. Each of ten posts resulted in full-output damage and a host submission. The texture comparison correctly reported zero upload bytes for those identical pixels. A second source of work was a stationary banner. Every 100 ms service poll published a new scene for the render worker to evaluate.

This sweep introduced tracking for the presented banner's delivery revision and effective expansion independently of notification history. At this stage every replacement carrying its existing freedesktop notification ID received a new delivery revision. Quick Settings continues to react to the inbox. On the desktop the output can reuse its existing snapshot while the shell still polls notification deadlines, actions, preferences and sound.

The nested workload used the actual D-Bus service on a 1280 × 720 Weston output at 125% scale. Each interval included the service round trips and observation time. The timing sweep used eight fresh processes in ABBA BAAB order, three eligible CPUs and one llvmpipe worker. The memory sweep repeated that order and sampled Linux smaps_rollup at interval boundaries. Values are medians of four runs per build. Shell CPU sums Linux scheduling time for threads present at both boundaries. Each cell shows the previous and revised measurements.

| Interval | Shell CPU ms | Render evaluations | Submissions | Ending PSS MiB | Ending private dirty MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| 10 history-only posts | 256.81 → 18.21 | 10 → 0 | 10 → 0 | 104.94 → 104.32 | 63.69 → 55.02 |
| Steady banner for 1.5 seconds | 6.91 → 4.08 | 15 → 0 | 0 → 0 | 106.51 → 107.73 | 64.67 → 56.03 |
| 10 posts behind a banner | 254.80 → 14.14 | 23 → 0 | 10 → 0 | 107.17 → 107.75 | 65.32 → 56.05 |

Each batch of ten hidden posts previously incurred 9,216,000 damaged output pixels. The revised batches had zero. Behind a banner the revised process used 9.27 MiB less private dirty memory and 0.58 MiB more proportional memory at the end of the interval. PSS also varied between processes. A separate profiler run recorded all three intervals through the normal CLI and the existing Quick Settings history workload still posted 64 messages, replaced eight and closed all 64.

Ten full-output states matched across 19 recordings, including the appearance and replacement of a critical banner, final dismissal and a live Quick Settings history update. A second workload enabled background blur and compared 14 states on both builds and the packaged replay. It covered a Wayland client frame callback beneath the banner, collapsed and expanded text, keyboard focus on action buttons, dismissal, timed expiry and a same-ID replacement in overview.

Linux 7.3.6 VKMS mirrored a floating SHM window at 125% scale and a fullscreen PRIME client at 100%, using 800 × 600 controllers at 56.250 and 60.317 Hz. The four runs produced 56 framebuffer captures. Both controllers matched the reference image and their kernel CRC at each stage. On the revised shell, history-only posts caused zero page flips with either client. A visible banner kept the fullscreen client composited, including after a new client frame. Dismissal restored direct scanout of the updated attachment. Both builds restored the original controller state. The first floating-window collection sampled the preceding flip before the banner reached the framebuffer. The final collector waited for the expected pixel change on both outputs. The fullscreen collector also skips the client's startup capability announcement when waiting for its frame acknowledgement. Physical GPU power and latency remain unmeasured.

This change keeps the combined raster for visible shell changes. A dedicated GPU banner layer would add a texture, composition work and an ordering dependency whenever blur samples another popup. The measured history and steady-banner intervals no longer need a render-worker evaluation. The cost of repeatedly replacing a visibly changing banner remains a separate workload.

### Replacing a visible notification

A sending app can use the same freedesktop notification ID to change text, change actions or renew a deadline. The new profiler workload makes twelve D-Bus replacements of each kind measured below. The height interval alternates a one-line body with a four-line body. The title interval alternates two titles of the same size. The renewals keep the displayed title, body and actions identical. An independent deadline check gives a persistent critical notification a short timeout, verifies that it remains visible, then observes expiry.

When the notification is the only changing shell filter, Strata repairs its previous and current backdrop bounds plus changed shell pixels. Damage includes newly exposed pixels when the banner shrinks. A first prototype reduced output repair but still uploaded 10,076,160 bytes across twelve height changes. Keeping the banner's raster allocation while the visible height stays at least half of its recent maximum reduced that to 2,793,472 bytes. Dismissal or a change of identity, scale or output geometry releases the retained height. Hit testing, accessibility and blur use the actual banner bounds. The service preserves notification history and deadlines independently of its visual revision.

The table gives whole-interval medians across four fresh shell processes per build in ABBA BAAB order. Weston hosted a 1280 × 720 Wayland output at 125%, with Gaussian notification blur, three eligible CPUs and a single llvmpipe worker. Shell CPU sums Linux thread scheduling times, render time sums the elapsed render evaluations, and PSS was sampled at the end of each interval. The eight runs shared the host with other validation workloads.

| Twelve replacements | Shell CPU ms, previous → current | Render ms, previous → current | Ending PSS MiB, previous → current | Frames, previous → current |
| --- | ---: | ---: | ---: | ---: |
| Title changes | 68.94 → 104.52 | 42.16 → 59.31 | 120.44 → 113.22 | 12 → 12 |
| Deadline renewals | 377.83 → 23.60 | 434.56 → 0.00 | 123.87 → 105.76 | 12 → 0 |
| Height changes | 375.94 → 170.70 | 384.77 → 116.98 | 122.95 → 108.14 | 12 → 12 |

Across twelve height changes at 125%, the previous build damaged 11,059,200 output pixels. The revised build damaged 485,792 with blur disabled, 1,624,896 with Gaussian blur and 767,232 with Dual Kawase blur. Refraction retained its full-output fallback, and also benefited from the smaller shell texture transfers. At 175%, Gaussian blur damaged 2,306,016 pixels and uploaded 4,904,148 bytes. Across twelve same-size title changes both builds uploaded 19,968 bytes and damaged 4,992 pixels. The title CPU increase in the mixed run did not reproduce in a separate warm-shell test. Four processes ran in ABBA order with no other concurrent graphics tests, each performing twelve warm-up edits and three measured batches of twelve. The six batches per build had median CPU times of 63.42 → 53.06 ms, render times of 36.68 → 32.29 ms and ending PSS of 120.74 → 120.32 MiB. Both timing sweeps support the same transfer and damage counts. The small title-only CPU difference is sensitive to run conditions.

Twelve full-output screenshots per configuration matched the preceding build with blur disabled, Gaussian blur at both scales, Dual Kawase and Refraction. A separate 14-state replay matched keyboard action focus, timed expiry, client updates and same-ID replacement in overview. An early fixed-delay screenshot sampled the preceding frame during a slow Refraction render. The settled replay waits for a new submitted frame and a change in host-window pixels when a visible change is expected.

Linux 7.3.6 VKMS mirrored an 800 × 600 fullscreen PRIME client at 56.250 and 60.317 Hz. All 36 framebuffer readbacks in the final comparison matched the kernel CRCs and reference images. The updated compositor issued zero page flips for a deadline renewal, composited the blurred banner over a new client attachment and returned to direct scanout on dismissal. Both builds restored the original display state. Physical-GPU transfer times, power and variable refresh remain unmeasured in this sweep.

### Reusing the blurred input to Liquid Glass

Changing a banner's height changes the shape used by Refraction. Its source pixels, base blur radius and glass preblur can stay identical. At 1280 × 720 and 125% scale, twelve resizes initially triggered 24 Gaussian draws, 24 Kawase draws and 12 Refraction draws. The new renderer issued the 12 Refraction draws and reused the input left in the existing GLES scratch texture. Screen damage fell from 11,059,200 to 767,232 pixels, a 93.1% reduction. Both builds presented all twelve changes and uploaded 2,793,472 shell texture bytes.

| Twelve banner resizes, Gaussian base and glass preblur | Previous → revised |
| --- | ---: |
| Shell process CPU ms | 2,140.36 → 181.10 |
| Elapsed scene preparation ms | 1,675.12 → 6.37 |
| Elapsed render evaluation ms | 2,091.61 → 128.14 |
| Ending PSS MiB | 144.09 → 145.28 |

The table gives medians of four fresh processes per build in ABBA BAAB order, on three eligible CPUs with one llvmpipe worker. The guest and other graphics validations had completed before timing began. Linux thread scheduling counters measure shell CPU across the whole interval, including workers that are present at both boundaries. Scene preparation is a subset of render evaluation. PSS comes from smaps_rollup at the interval boundary. Shader identification used separate runs with GLES source compilation enabled. The normal CLI report now includes scene and render time, repaired pixels, damaged pixels and uploaded bytes for each notification interval.

| Blur configuration | Previous draws across twelve resizes | Revised draws | Revised screen damage in pixels |
| --- | --- | --- | ---: |
| 125%, Gaussian base and glass preblur | 24 Gaussian, 24 Kawase, 12 Refraction | 12 Refraction | 767,232 |
| 175%, Gaussian base and glass preblur | 24 Gaussian, 48 Kawase, 12 Refraction | 12 Refraction | 1,510,272 |
| 125%, Gaussian base, glass preblur disabled | 24 Gaussian, 12 Refraction | 12 Refraction | 767,232 |
| 125%, Dual Kawase base and glass preblur | 72 Kawase, 12 Refraction | 12 Refraction | 767,232 |

A separate texture for each widget would keep its blurred input alive through changes to other effects. At 1280 × 720 each additional full-size RGBA8 texture needs 3.52 MiB. The selected implementation records which filter owns the input currently in scratch. A competing filter can evict it, a changed backdrop requires fresh blur passes, and a multi-stage chain keeps its existing execution order. A Color → Refraction pipeline ran the same tracked blur and Refraction draws on both builds and retained full-output repair on resize.

A maximized Wayland client repainted two patches six times, one beneath the banner and one away from it. Each repaint triggered two Gaussian draws, two Kawase draws and one Refraction draw on both builds. Each immediately following resize needed one Refraction draw on the revised build. Across the six client paints, screen damage was 5,529,600 → 354,492 pixels. Verified changes inside and outside the glass matched the reference at every step.

The nested visual comparison covered 114 pairs of full-output images. It exercised live changes to fractional scale, blur enablement, tint and base method, two glass surfaces stacked over each other, keyboard action focus, timed expiry, overview and a changing client. All images matched. The Linux 7.3.6 VKMS guest produced 40 framebuffer readbacks from two 800 × 600 mirrored controllers running at 56.250 and 60.317 Hz. The two builds, both heads and the kernel CRCs agreed at every step, including a second resize after changing the fullscreen PRIME client. Both builds restored direct scanout after dismissal and restored the original modes on exit. Physical GPU timing and power remain unmeasured.

The companion `strata-refraction-replay.tar.gz` contains the captures, traces, reverse source patch and replay drivers. Running `python3 verify.py` inside the extracted archive recalculates the results offline. For a live check from this source tree, use `tools/profile-shell.py` with `tools/profiling/notification-workload.py` and `--workload-arg=--replacements` as described in the profiling guide.

### Retaining output-relative stages before Refraction

A surface changing shape previously reran a Color → Refraction chain in full. The tint uses the supplied pixels and fixed color parameters. A resize can reuse the result of the tint and the glass preblur, then draw Refraction for the new bounds. The same renderer rule applies to a shared shell surface such as Quick Settings. The change uses the existing scratch texture. An exhaustive classification records which stages require surface bounds, and a unit test compares the actual GLES uniforms for two different surface rectangles.

| Twelve notification height changes at 125% | Previous → revised |
| --- | ---: |
| Filter draws, Gaussian base and tinted glass | 72 → 12 |
| Damaged physical pixels | 11,059,200 → 767,232 |
| Shell process CPU ms | 2,136.18 → 178.63 |
| Elapsed scene preparation ms | 1,674.72 → 6.60 |
| Elapsed render evaluation ms | 2,039.65 → 129.49 |
| Ending PSS MiB | 149.66 → 150.98 |

These are whole-interval medians from eight fresh processes in ABBA BAAB order, three eligible CPUs and one llvmpipe worker on a 1280 × 720 Weston output. Four processes per build ran the same D-Bus workload after the virtual DRM run finished. A separate pilot series overlapped a test-client build and is reported separately in the raw summary. Shell CPU sums Linux scheduling time for threads present at both samples. PSS was sampled at the end of each interval. Twelve visible edits still submitted twelve frames on both builds, with 2,793,472 shell texture bytes uploaded. Time in scene preparation is part of render evaluation. Pass counts came from separate runs with the binary program cache disabled so the probe could identify the GLES sources.

A longer chain added luminosity, noise, color-space conversion in both directions, a derivative filter, downscale, upscale and two-pass pixelation. Twelve resizes issued 180 tracked draws on the previous build and 12 on the revised build. A 175% test used a Dual Kawase base. Pipelines with a preceding Corner, Wave or custom Dual Kawase Blur, and a pipeline with Color after Refraction, kept their original draws and full-output repair. These cases cover bounds-dependent uniforms, animation state, a masked blur stage and processing order.

Six keyboard toggles of the Quick Settings size control ran 36 tracked filter draws on the previous build and six on the revised build. The shell inspector confirmed keyboard focus before the test pressed Return. Both sizes and the subsequent return to the desktop matched the reference. Popup transitions continued to present animation frames between those states.

A second client changed content underneath the banner six times. Every client change reran the Gaussian, Color, Kawase and Refraction passes. Each following resize reused the updated input. An image stage was also held in the decode worker through two presented sizes. Releasing the worker caused an asset-origin submission on the stationary banner. A subsequent resize used the newly sampled image. Switching to a missing image reproduced the recorded color-only result. Reordering two active stages, changing scale and switching the filter off and on also produced the expected images.

Across the nested cases, 152 paired full-output captures matched. The virtual DRM guest produced 40 readbacks across two mirrored 800 × 600 outputs, nominally 56.250 and 60.317 Hz. Both builds and both kernel CRC streams agreed across ten states, including renewals, attachment changes, resize after a new client frame and the return to direct scanout. In an earlier guest run a full client update took 51.63 seconds, exceeding the test client’s default 45-second deadline. The repeated full comparison gives the test client 180 seconds per callback or release. Both builds restored the display configuration. Physical GPU latency and power remain unmeasured.

The companion `strata-glass-chains.tar.gz` includes the recorded inputs, traces, screenshots, comparison patch, verifier and replay commands. The normal notification replacement workload also reproduces the color-chain comparison when the notification profile is configured with Color followed by Liquid Glass.

## Serving the shell accessibility cache

At 175% scale on nested Weston with llvmpipe, a native AT-SPI client issued 200 sequential `Cache.GetItems` calls per surface after the output settled. Three fresh shell processes per build ran in alternating order. Each return included the complete object list. The reported CPU value is the median of the three process-main-thread CPU measurements divided by the query count. Round-trip figures are medians of the per-run median latencies.

| Surface | Dispatch CPU per query, rebuilt reply | Dispatch CPU per query, retained reply | Client round trip, rebuilt | Client round trip, retained |
| --- | ---: | ---: | ---: | ---: |
| Panel | 179 µs | 93 µs | 555 µs | 457 µs |
| Calendar | 592 µs | 225 µs | 1,317 µs | 1,097 µs |

All twelve measured bursts submitted zero frames. Rebuilding an identical D-Bus variant per request cost the calendar more CPU because it contains date cells and additional sections. The publisher now retains one immutable reply and releases it when the tree or its registry parent changes. The comparison covers the dispatch and client query path on this software-rendered session. Physical GPU timing and screen-reader speech latency require separate measurements.

## Reading Quick Settings slider values through AT-SPI

A libatspi client opened Quick Settings on a 1280 × 720 nested Weston output at 125% scale. After the popup settled, a synchronous D-Bus client read `CurrentValue` 240 times, rotating between the speaker, microphone and backlight. Each burst used a fresh shell process. Six bursts ran in A–B, B–A, A–B order with three eligible CPUs and one llvmpipe worker. The earlier implementation built all six property variants for each read. The current implementation builds the requested variant and checks whether any of the three presented levels changed before serving the request.

| Median of three runs | Earlier implementation | Current implementation |
| --- | ---: | ---: |
| Dispatch thread CPU per query | 61 µs | 51 µs |
| Client median round trip | 377 µs | 321 µs |
| Client p95 round trip | 1,006 µs | 897 µs |
| Frames submitted over 720 queries | 0 | 0 |

Runs overlapped in timing range. The CPU figures cover the dispatch thread during the burst and include other work on that thread. They exclude the device worker, D-Bus daemon and client. Read-only queries left the display idle in every run.

Separate interaction replays used an expanded popup at 125% and a compact popup at 175%. Moving the focused brightness slider with Right and Left reported 42%, 52% and 42% through AT-SPI. Increasing speaker volume from 65% to 81% changed the captured panel and slider. Restoring 65% through an external device event reproduced the original full-output capture pixel for pixel in both layouts. Speaker, active recording source and backlight were simulated. Rendering used Mesa llvmpipe. The companion `strata-atspi-values.tar.gz` contains the replay, six query measurements, interaction traces and full-size captures.

## Locating shell controls through AT-SPI Component

A libatspi client traversed the panel, calendar, Quick Settings and resized Quick Settings trees. Each rectangle matched the shell inspector in all three coordinate spaces. A nested pointer opened the clock, selected a calendar cell and changed brightness using the returned coordinates. The Quick Settings size control emitted a bounds change with the resulting popup rectangle. The lock replay removed every output and component path. A separate Rust test moved one of two differently scaled outputs and checked negative screen coordinates, parent-relative offsets, overlapping children and cache reuse.

Three fresh software-rendered processes per layout ran 200 sequential screen-extents queries on the visible brightness slider. These are medians of the three per-run measurements. The fractional scale and initial Quick Settings layout both vary between rows.

| Initial layout | Dispatch CPU per query | Client round trip | Client p95 | Idle process PSS | Submitted frames |
| --- | ---: | ---: | ---: | ---: | ---: |
| Expanded at 125% | 25.4 µs | 163 µs | 412 µs | 140.2 MiB | 0 |
| Compact at 175% | 32.7 µs | 168 µs | 323 µs | 141.0 MiB | 0 |

The PSS sample covers the whole shell process, including the GLES software renderer. The dispatch CPU sample covers the main thread during the burst. Six full-size Quick Settings captures matched images from the preceding build. The nested runs used a single 1280 × 720 output and simulated device responses. Physical GPU and multi-monitor behavior require hardware validation. The companion `strata-atspi-geometry.tar.gz` contains the harness, captures, timing samples and comparison script.

## Requesting keyboard focus through AT-SPI

A native libatspi client made 160 focus requests on the currently selected calendar day, followed by 60 requests alternating between two dates. Six fresh nested shells ran in A–B, B–A, A–B order at 125% scale. A reconstructed every output’s AT-SPI tree to resolve each request. B decoded the stable object path, captured the current semantic surface on the requested output and followed the control’s ancestor IDs. A successful change still publishes an updated accessibility tree before returning. These are medians of three runs per build.

| Workload | Earlier dispatch CPU per call | Revised dispatch CPU per call | Earlier client median | Revised client median |
| --- | ---: | ---: | ---: | ---: |
| Request current focus | 81.6 µs | 59.6 µs | 196 µs | 186 µs |
| Alternate dates | 411.5 µs | 412.5 µs | 1,073 µs | 1,136 µs |

Every same-focus burst submitted zero frames. The alternating bursts both had a median of two frames through settling. The earlier process used 127.2 MiB median PSS after alternating and the revised process used 126.8 MiB. The samples support reducing work on repeated requests. The alternating workload includes publishing changes to assistive clients and scheduling the changed calendar, and showed similar dispatch CPU costs across builds.

Separate 125% and 175% tests compared full-output captures for focus on a calendar day and on brightness. In all four comparisons, assistive focus produced the same pixels as keyboard navigation. The compact test exercised device pagination and a real client shortcut inhibitor also received Return while it owned the keyboard. These results cover software-rendered nested sessions. The companion `strata-atspi-focus.tar.gz` contains scripts, traces, fixtures and captures.

## Reading Unicode ranges from the Run dialog

A libatspi client opened the live Run dialog, set a 1,600-character command containing 3,200 UTF-8 bytes, and read 320 short ranges near its end after the output settled. Twelve fresh nested processes used one llvmpipe thread, three eligible CPUs and 125% scale. The two builds ran in A–B, B–A, A–B order followed by B–A, A–B, B–A. The earlier build scanned from the beginning for both offsets. The revised build retains a byte position every 64 Unicode scalar values. The revised editor also publishes a revision on input changes so accessibility reads can see edits before a paint.

| Median of six runs per build | Scan from start | Indexed |
| --- | ---: | ---: |
| Dispatch thread CPU per request | 35.8 µs | 38.7 µs |
| Client median round trip | 182 µs | 157 µs |
| Client p95 round trip | 442 µs | 397 µs |
| Frame submissions during 1,920 requests | 0 | 0 |

The first three runs per build gave a higher median client latency for the indexed version. Across all six runs the median moved in the other direction. The dispatch CPU sample includes unrelated compositor work during the burst. These measurements do not establish a general IPC speedup.

The standalone lookup workload inside the Rust test binary timed 100,000 offsets on the same text. Resolving one near-end position took 1,828 ns by scanning and 57 ns using the index. Constructing the published text snapshot and its 24 interior checkpoints took 14.4 µs with 256 bytes of allocated checkpoint capacity. ASCII and short Unicode commands use zero checkpoint allocations. The shell keeps the index with published text objects, bounding the lookup to at most one 64-character block.

At 125% and 175%, the client set and reversed a selection, typed into it and read it through the shell’s accessibility bus. Both full-output captures matched keyboard navigation of the same field. Replaying each sequence of insertion and deletion events reconstructed the final command. A separate replay passed with the developer inspector disabled. The companion `strata-atspi-text.tar.gz` contains the fixtures, screenshots, event streams and timing samples.

## Looking up visible command characters

The Run dialog projects its shaped line into a retained list of visible grapheme cells when a client asks for text geometry. A pair of queries resolves a scalar offset to its visible rectangle, then finds the scalar at the center of that rectangle.

| Nested output scale | Submitted frames across 640 queries | Main-thread CPU per query | Client median per pair | Client p95 per pair |
| --- | ---: | ---: | ---: | ---: |
| 125% | 0 | 48.3 µs | 454 µs | 782 µs |
| 175% | 0 | 48.1 µs | 456 µs | 739 µs |

Each run used a fresh nested software-rendered session, a single llvmpipe thread and a 1,600-scalar command. The client made 320 pairs of synchronous libatspi calls after the output settled. Dispatch CPU includes other work on the Wayland thread during that burst. These two samples provide an end-to-end cost for the workload.

The isolated Rust benchmark performed 1,000 pairs at each scale on an already-shaped line. At 125%, rebuilding the visible-cell map took 69.8 µs per pair and reusing it took 0.065 µs. At 175%, the corresponding times were 66.4 µs and 0.060 µs. Each retained list contained 28 visible cells and used 768 bytes of vector capacity. These figures exclude IPC. The retained path allocates on first use, rebuilds after relevant edits or layout changes, and keeps the last requested projection. Alternating requests between different projections can therefore rebuild it. Reuse the existing shaped line when its metrics match. Preparing a private editor on a miss preserves the active output’s input geometry.

In the 1280 × 720 framebuffer captures, the four reported selection edges matched the changed pixels at both scales. Moving the caret at the end of a mixed Hebrew and Latin command changed exactly two columns. The projected logical edges mapped to the two changed columns at 125% and within one physical pixel at 175%. A short command painted identically after replacing a long, horizontally scrolled command and after starting with an empty editor. The keyboard and AT-SPI selection captures also matched. These checks used Weston and GLES on Mesa llvmpipe.

Run the isolated benchmark with `cargo test --locked --profile preview --features settings-app --bin strata-shell profile_command_geometry -- --ignored --nocapture`. The text-geometry replay archive contains the live client, pointer input fixture, timing samples, captures and comparison script.

## Wayland clipboard transfers from the Run dialog

A libatspi client copied one emoji from the visible command entry. A separate GTK4 Wayland client received and checked the selection through GDK. Each burst ran on a settled 1280 × 720 nested output with the inspector disabled, three eligible CPUs and one llvmpipe thread.

| Output scale | Copy and receive pairs | Submitted frames | Client median per pair | Client p95 per pair | Main-thread CPU per pair | Process RSS change over burst |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 125% | 128 | 0 | 0.632 ms | 1.730 ms | 181 µs | +12 KiB |
| 175% | 128 | 0 | 0.665 ms | 1.220 ms | 115 µs | +8 KiB |

The elapsed times include Python’s control channel, GTK4, D-Bus and Wayland. CPU and RSS include concurrent shell work. Each scale had one run. The measurements establish that clipboard reads can finish without painting a frame. They do not establish a performance difference between the scales.

When the seat receives a new client selection it records the owner's preferred UTF-8 MIME spelling. Paste sends one request and reads on a nonblocking socket through calloop. The reader keeps at most the command’s available byte budget and a fixed 1 KiB read buffer. The deadline releases an unresponsive owner. A compositor-owned text selection uses the existing string for internal reads. Outgoing Wayland writes run on the GIO I/O pool, including handling backpressure on a nonblocking receiver. A bidirectional replay also checks the screenshot PNG offer, all six keyboard shortcuts, stale transfers, locking and recovery.

The complete framebuffer after pasting a mixed Unicode command matched direct editing at both tested scales. The clipboard replay archive includes the GTK4 peer, exact-MIME native Wayland fixture, lock client, pixel comparisons and frame traces.

## Selected window title

Set `STRATA_PROFILE_RASTER_CAPTIONS=0` to measure the GLES atlas or `STRATA_PROFILE_RASTER_CAPTIONS=1` to measure the CPU raster with the same shell binary. Without an override, each output uses its render worker’s GLES device classification. For an isolated warm dispatch benchmark, run the following command.

```sh
cargo test --profile preview --features settings-app --bin strata-shell typography::profile::switcher_caption_publication -- --ignored --nocapture
```

The nested six-window replay cycled Alt+F8 at 175% scale on a 1280 × 720 Weston host with Mesa llvmpipe. Four fresh processes per mode each contributed 24 selections after six warm-up changes. CPU covers Strata and the Mesa workers in its process. PSS comes from `smaps_rollup`. A separate GL-call trace measured uploads and draw counts.

| Metric | CPU raster caption | GLES glyph atlas |
|---|---:|---:|
| Whole-frame render time, median | 37.60 ms | 38.19 ms |
| Whole-frame render time, p95 | 56.59 ms | 78.13 ms |
| Process CPU per selection, median | 39.74 ms | 39.98 ms |
| Dispatch thread CPU per selection, median | 1.94 ms | 1.95 ms |
| Process PSS, median | 133.94 MiB | 136.90 MiB |

The six cold caption uploads totaled 12,172 bytes at 125% and 21,688 bytes at 175%. The six titles used 32 glyph placements in six instanced draws. The 24 measured warm changes each needed one draw and no caption upload. Rejecting the atlas vertex shader produced 32 single-placement draws for the six titles at 175%. Eight full-frame captures at each scale and eight with forced shader rejection matched the CPU reference exactly. The software-renderer default follows the whole-frame result. Physical GPU frame costs remain unmeasured.

## Application and grouped window captions

The app-switcher workload shows six GTK4 applications in one row. At 125% scale their 32 glyph placements shared one 190 × 14 RGBA page (10,640 bytes). At 175% they shared one 245 × 18 page (17,640 bytes). Cycling through all six selections drew that page once per selection. Rejection of the atlas vertex shader at 175% produced 192 single-placement draws across the six selections.

| App-switcher workload | Raster captions | GLES captions |
|---|---:|---:|
| Six-label fit, paint and publication at 125%, median | 13.69 µs | 6.08 µs |
| Six-label fit, paint and publication at 175%, median | 20.80 µs | 6.21 µs |
| Whole-frame time at 175% on llvmpipe, median | 33.99 ms | 35.36 ms |
| Whole-frame time at 175% on llvmpipe, p95 | 43.16 ms | 87.06 ms |
| Process CPU per selection, median | 36.74 ms | 37.64 ms |
| Process PSS, median | 159.98 MiB | 160.46 MiB |

The first two rows use the median of five warm benchmark medians and exclude GLES submission. The nested runs used three fresh processes per path, six warm selections and 24 measured selections per process. They used the same binary with the caption override, a 1280 × 720 Weston host, one llvmpipe worker and three-CPU affinity. An independent GL trace checked how often the renderer uploaded and drew the page. Physical GPU timings remain unmeasured.

The app-row, notification and grouped-preview comparisons covered 125% and 175% scaling, right-to-left layout, mixed Arabic and Latin text, keyboard selection in the member row, shader rejection and 300% text. All differing pixels fell within caption bounds. The largest difference was two levels in an 8-bit channel when blending glyph edges. The enlarged-text and existing window-mode replays matched exactly.

To measure CPU caption work locally, run:

```sh
cargo test --profile preview --features settings-app --bin strata-shell typography::profile::application_caption_row -- --ignored --nocapture
```

## Full-size application and window icons

The switcher can publish the full-size Yaru icons as a retained sprite page. For six distinct 96-logical-pixel icons, the first upload was 345,600 bytes at 125% and 677,376 bytes at 175%. Six consecutive selections each submitted one icon draw with six instances. A repeated Files icon occupied just 57,600 bytes at 125% across the six placements. Rejecting the atlas shader at 175% preserved the page and used 36 individual draws for the six selections.

The CPU painter now copies opaque texels and skips transparent black. Mixed-alpha texels retain the previous saturating source-over calculation. A separate experiment compared this per-pixel check with classifying runs of 4, 8 and 16 pixels at a time. On the six captured Yaru images the per-pixel check was fastest at both output scales. An all-translucent stress image favored the 16-pixel implementation. The selected implementation adds no content classification pass or image metadata.

| Warm CPU work for six resolved Yaru icons | Previous raster | Updated raster | Publish GLES placements |
|---|---:|---:|---:|
| Row at 125% | 243.4 µs | 84.4 µs | 0.75 µs |
| Row at 175% | 504.7 µs | 252.9 µs | 0.76 µs |

Each value is the median of five process medians. The benchmark excludes caption fitting, GPU submission and presentation. The keyboard replay below includes normal switcher layout, painting and submission. It holds caption policy constant on the GLES glyph atlas in both arms.

| Nested llvmpipe at 175% | Raster icons | GLES icon page |
|---|---:|---:|
| Median dispatch CPU per selection | 2.06 ms | 1.65 ms |
| Median process CPU per selection | 34.41 ms | 35.62 ms |
| Median frame time through submission | 32.18 ms | 33.48 ms |
| p95 frame time through submission | 46.42 ms | 49.37 ms |
| Median proportional set size | 164,039 KiB | 164,719 KiB |

Three fresh processes per arm ran on the same three CPUs with one llvmpipe worker and a 1280 × 720 host. Each contributed 24 measured selections following six warm changes. Separate GLES tracing checked page uploads and draws. Software rendering keeps the raster default in light of the observed frame costs. Physical GPU latency, memory and power costs remain unmeasured.

The replay exercises fractional scales, repeated images, the icon-only window switcher, live preview badges, shader rejection, 300% text, right-to-left member navigation and an incoming notification. The report uses the inspector to check selection and geometry. The complete output must match outside the expected icon rectangles, with a maximum difference of one 8-bit RGB level inside. Oversized text and the visible member row require exact frames. The switcher icon evidence bundle includes the RGB captures, independent GLES recorder and raw timing samples.

```sh
cargo test --profile preview --features settings-app --bin strata-shell typography::profile::application_icon_row -- --ignored --nocapture
python3 tools/profiling/report-application-captions.py --layer icons raster-run atlas-run
```

## Settled switcher selection and fractional GTK4 window edges

The preceding nested trace submitted all 921,600 output pixels for each application selection even when both foreground page arrays stayed the same. The retained stage now combines changes in the base shell raster with the on-screen bounds of replaced icon and glyph layers. Shared page identity makes the unchanged-layer check constant time. A replaced page contributes both its old and new bounds. This conservatively repairs a changing title and also handles reordering, clipping, removal and overlapping sprites.

At 125% scale, four ordinary moves between adjacent application cells damaged 50,400–53,200 pixels per selection. Wrapping from the last cell to the first damaged 151,200. At 175% the respective figures were 98,000–101,920 and 290,080. The raster difference can span the unchanged cells between two modified cells on the same scanline. Live thumbnail selection, entering a member row, dismissal animations and stacked backdrops retain their wider repairs. A shader-rejection replay exercised individual draws under the partial scissor.

The first partial-repaint candidate exposed a fractional window edge whose color depended on how often the whole stage had been painted. GTK4 advertised a 330 × 190 logical opaque region and supplied a 413 × 238 ARGB buffer at 125%. The rounded-up border texels held partial coverage. Strata now excludes destination samples that reach those texels from the opaque hint. The captured buffer format distinguishes alpha-bearing attachments from intrinsically opaque ones. The final desktop and its dual-Kawase inputs use the resolved desktop RGB independently of the alpha byte stored in a client’s hinted region.

The unhinted controls use the same GTK4 buffers with each opacity hint removed at the Wayland client boundary. Six real applications exercised 125% and 175% over the default wallpaper. Additional controls used 132/120 and 137/120 scale over a solid colored background. A separate pixel-center calculation checked 94,371,420 destination samples across all 421 protocol scale values between 50% and 400%. The subsurface replay covered hint changes, moving and restacking children, unmap and remap on both the desktop and overview. A 250% overview test switched the running GTK4/libadwaita Settings application from Appearance to Windows and returned to the desktop.

To compare two recorded runs, use the strict full-frame option.

```sh
python3 tools/profiling/report-application-captions.py full-run partial-run --exact
```

| 1280 × 720 application switcher at 175% | Forced full composition | Retained repair |
|---|---:|---:|
| Median damaged and repaired pixels | 921,600 | 99,960 |
| Median frame time through submission | 35.43 ms | 6.38 ms |
| p95 frame time through submission | 57.21 ms | 19.69 ms |
| Median time to draw the output | 23.37 ms | 3.02 ms |
| Median process CPU per selection | 37.45 ms | 9.12 ms |
| Median dispatch CPU per selection | 1.77 ms | 1.70 ms |
| Median process proportional set size | 166,326 KiB | 166,433 KiB |
| Median shell raster upload | 399,840 bytes | 399,840 bytes |

The keyboard replay used one llvmpipe worker on three CPUs. Both arms forced GLES icon and caption pages. Three fresh processes per arm each contributed 24 measured selection changes after six warm-up changes. The largest timing difference was in drawing the output. The same raster upload volume reached GLES in both arms. A separate GL trace recorded 24 warm icon draws with zero icon texture uploads. Sixteen draws submitted two icons, four submitted three and four wraparound selections submitted six.

The evidence verifier confirmed 141 exact full-output comparisons. At 110% it also compares the default textured wallpaper with and without the clients’ opacity hints. Changing hints changes the geometry submitted for the wallpaper. Seven pixels in each open checkpoint and eight after dismissal differed by one 8-bit RGB level in that separate control. With the same hints, full and partial composition matched at every pixel. These CPU and frame measurements are from nested software GLES. Physical GPU latency, power and KMS scanout costs remain unmeasured for this workload.

### Cells at opposite ends of the switcher

Six GTK4 clients ran on a 1280 × 720 nested Wayland output at 175% scale with one llvmpipe worker. Holding Alt and alternating Left and Right exercised the first and last application cells. The inspector checked which cell had focus after every event. Each renderer contributed 72 measured frames from three fresh processes with six warm-up moves per process.

| Wraparound measurement | Previous renderer | Two uploads, one stage scissor | Two uploads, two stage scissors |
|---|---:|---:|---:|
| Median bytes uploaded | 1,160,320 | 407,680 | 407,680 |
| Median pixels repaired | 290,080 | 101,920 | 101,920 |
| Median frame through submission | 12.87 ms | 11.41 ms | 6.08 ms |
| p95 frame through submission | 24.91 ms | 16.07 ms | 17.56 ms |
| Median stage composition | 1.05 ms | 1.09 ms | 2.49 ms |
| Median output draw | 7.92 ms | 8.14 ms | 1.40 ms |
| Median process CPU per event | 15.34 ms | 13.74 ms | 8.84 ms |
| p95 process CPU per event | 23.45 ms | 18.89 ms | 29.13 ms |
| Median process PSS | 165,740 KiB | 167,082 KiB | 166,207 KiB |

Two stage scissors reduced median frame and process CPU time enough to retain the change. The second replay increased stage composition time. The single-scissor intermediate had the lowest p95, and the final renderer had the highest p95 process CPU. These samples support a median improvement on software GLES. Display latency, hardware bandwidth, GPU time and power remain unmeasured for this change.

A separate cyclic control examined 20 adjacent selection moves per renderer. Each used one upload, and the median repair covered 98,000 pixels throughout. Median frame time was 6.52 ms before and 6.49 ms after. A separate Rust benchmark repeatedly compared the same two immutable RGBA buffers captured at the GLES upload boundary. Discovering the gap increased median wraparound comparison time from 191 to 263 µs across five trials. Identical buffers produced zero damage, a one-texel edit produced one 16-pixel block and a dense edit retained one rectangle. The benchmark applied every returned rectangle and checked the entire resulting buffer against the requested image.

In separate GLES traces, all 24 measured wraparound moves in the final renderer issued two 208 × 245 subimage uploads at x = 48 and 1024. Inside the same key-event interval GLES drew one icon under each stage scissor. The preceding renderer issued one 1184 × 245 subimage upload and drew six icons. The transfer-only intermediate sent both small rectangles and drew six icons. All three reused the resident icon page.

An EGL readback test forced rejection of the first or second rectangle in a split upload. It checked both successful full replacement and failure of that replacement followed by a retry. When the first rectangle had already reached GLES, preparing the next immutable raster still recovered the complete requested image.

Across 83 full-output comparisons, every RGB pixel and switcher inspector state matched. The replay covered 125% and 175% scale, full-stage repaint controls, application icons, live window previews with badges, RTL group navigation, CPU raster fallback, rejected atlas shaders, dual-Kawase blur, a stacked notification and dismissal.

### Reusing panel pixels during a notification replacement

The timing build exercised the regular repaint and retained-panel paths using an environment selector. At 125% scale, twelve private Weston sessions each received one critical notification and 30 same-ID title edits over D-Bus. Six processes per arm contributed their last 24 edits. The second set reversed the arm order. One llvmpipe worker and three eligible CPUs served each session. The panel component timer covers the dispatch-side background and controls. Linux scheduler deltas cover the dispatch thread and the entire process through observation of the next submitted frame. Rendering time comes from the compositor frame CSV.

| Per title change | Repaint panel | Reuse panel |
|---|---:|---:|
| Median panel paint or restore | 140.02 µs | 27.27 µs |
| p95 panel paint or restore | 352.66 µs | 362.26 µs |
| Median dispatch CPU | 0.88 ms | 0.83 ms |
| Median process CPU | 3.78 ms | 3.90 ms |
| p95 process CPU | 10.26 ms | 24.79 ms |
| Median render time | 2.38 ms | 2.81 ms |
| p95 render time | 5.17 ms | 15.37 ms |
| Median process PSS | 123,350 KiB | 123,624 KiB |

Each warm edit uploaded 1,664 GLES bytes and damaged 416 output pixels in both arms. Each active capture retained 204,800 bytes at 125%. The first appearance used zero retained bytes. The first compatible edit paid to paint and capture, and the following 29 edits reused it. Twelve deadline-only renewals submitted zero frames in the visual workload.

The first prototype checked the transparent rows below the panel one byte at a time. In a separate optimized Rust benchmark, checking 1,044,484 transparent bytes took 563 µs with that loop and 12 µs using slices of a 4 KiB zero block. A nonzero final byte was detected in both. The median first capture cost including panel paint was 1,027 µs with the scalar check and 521 µs with the block check. A late edit still requires a full panel paint when its visual inputs change or the previous raster was vertically clipped.

The verifier checked 138 full-output image pairs, including Gaussian blur at 125% and 175%, Refraction, blur disabled, a changing Wayland client, action focus, overview and a notification stacked with Quick Settings. Live clock-format, font-size and output-scale changes each repainted the panel, and subsequent updates reused the newly painted state. A timing checkpoint now waits for the host to display the last submitted frame before taking its screenshot. Physical GPU time, presentation latency and display power were outside this nested software run.
Original order median frame time was 2.52 ms for repaint and 2.90 ms for retention.
Reversed order median frame time was 2.19 ms for repaint and 2.70 ms for retention.

The default keeps regular panel painting. Retention reduced the work done inside the panel component and added resident row storage, while whole-frame median rendering time increased in both timing sets. The opt-in `STRATA_PROFILE_RETAIN_PANEL=1` enables hardware and workload comparisons. The final executable ran with the selector absent and with the selector enabled. Its component traces and settled screenshots confirmed both policies during repeated title edits and live changes of clock format, text size and fractional scale.

### Two separated groups of client damage

A native Wayland SHM client changed eight 5 × 60 bands on each commit. The two groups together changed 2,400 device pixels on a 1280 × 720 desktop at 100% scale. Previously the retained GLES stage replayed the shell over a single 946 × 267 box. Two 50 × 60 scissors now cover the same updates. The output damage history still receives the eight original rectangles. Grouping bounds the number of layer replays even when each group contains several strips.

| Nested llvmpipe measurement | Previous | Grouped |
| --- | ---: | ---: |
| Stage pixels per sparse repaint at 100% | 252,582 | 6,000 |
| Stage pixels per sparse repaint at 150% | 289,192 | 14,679 |
| Median render through submission at 100% | 3.108 ms | 1.143 ms |
| p95 render through submission at 100% | 4.648 ms | 2.087 ms |
| Process CPU per callback, frame tracing off | 4.242 ms | 2.397 ms |
| Median process PSS, frame tracing on | 145.60 MiB | 146.09 MiB |

The frame distributions cover nine samples per version across three interleaved processes, totaling 779 previous and 794 grouped client paints. One previous service update with 320 damaged pixels was excluded from those frame distributions. The CPU measurement with tracing off includes 534 previous and 536 grouped callbacks. Replaying the layer stack twice increased median composition command time from 162 to 199 µs. Median time in output repair fell from 2,037 to 66 µs. These are render-worker wall times on Weston and llvmpipe. Physical GPU execution time and power require separate measurement.

The ordinary two-square control kept two scissors. Over nine samples per version, median render time was 1.172 and 1.182 ms respectively. A Quick Settings filter at 150% kept one 55,311-pixel box. All 15 nested checkpoints matched the full-redraw reference in both versions, including when the painted bands were erased. In a 56.250/60.317 Hz mirrored VKMS guest, all eight grouped primary-plane captures matched the corresponding forced-full frames and kernel CRCs. An independent comparison of the painted and erased images found exactly 2,400 changed pixels.

### Wayland frame callbacks after a native page flip

The previous callback scheduler waited until the output's nominal deadline even when DRM had already confirmed a new presentation. The dispatch thread now uses the page flip to release eligible callbacks. It still uses a timer for a frame that produces no new presentation. On a mirror group, the release follows the last participating controller's event.

A fullscreen PRIME client alternated two prepared 800 × 600 buffers and requested callbacks on the unchanged buffer. Two processes per version ran in previous, revised, revised, previous order on each output configuration. Each version produced 108 timed paints and 60 callback-only updates per configuration, excluding the initial paint per process. The numbers below measure the interval from the final kernel flip timestamp to the client's observation of its callback in a Linux 7.3.6 VKMS guest using QEMU TCG and llvmpipe. The client polls for events, so its observation includes polling and guest scheduling.

| Output | Previous median | Revised median | Previous p95 | Revised p95 |
| --- | ---: | ---: | ---: | ---: |
| 60.317 Hz | 7.539 ms | 4.303 ms | 13.432 ms | 7.504 ms |
| 60.317 and 56.250 Hz mirrored | 5.392 ms | 3.961 ms | 12.561 ms | 7.658 ms |

Nine single-output paints and 24 mirrored paints arrived ahead of the previous software deadline even after allowing 1 ms for timestamp quantization. Callback-only updates caused zero extra direct flips. The shortest interval between callback timestamps on those updates was 16 ms on the single output and 17 ms in the mirror group. Final primary-plane pixels and kernel CRCs matched the reference on every selected controller.

Process CPU increased from 34–35 to 36–39 ticks per run on the single output and from 35 to 37–39 on the mirror group. Ending PSS ranged from 128.8 to 146.9 MiB before the change and 129.1 to 129.8 MiB after. Two short tracing-enabled runs per version establish neither a CPU nor a memory saving. Physical panel timing, VRR range and energy use still require hardware measurements.

A separate mirrored run checked all 12 direct, overlay and composited stages against reference images and both CRTC CRCs. Six bursts of seven SHM commits produced 35 confirmed flips and 35 page-flip-paced completions. Six subsequent callback-only updates on a fresh client produced six timer-paced completions and zero flips. In the whole session, 31 flips overlapped preparation of a subsequent frame. On nested Weston, five 0.4-second samples per workload covered 30, 144, 59.94 and 120 Hz, including an intervening unknown-rate announcement. All measured completions used the timer. The static workload delivered 166 callbacks with zero submissions. The damage workload delivered 112 callbacks and submitted 112 frames.

### Render-worker activity on quiet lock screens

A fullscreen nested session locked through the configured keyboard shortcut on a 1280 × 720 Weston output. A private Wayland client held the lock while showing a blank frame, its mapped SHM surface and a blank frame again after removing that surface. Each build ran twice with queue tracing and twice with tracing off. Each run sampled all three states for 2.2 seconds each. Both comparisons used previous, revised, revised, previous order.

| Measurement | Previous | Revised |
| --- | ---: | ---: |
| Completed lock snapshots over 13.2 quiet seconds, queue tracing on | 132 | 0 |
| Render-thread scheduler slices over 13.2 quiet seconds, tracing off | 133 | 0 |
| Median render-thread CPU, tracing off | 0.721 ms/s | 0.000 ms/s |
| Median process CPU, tracing off | 4.081 ms/s | 3.041 ms/s |
| Median process PSS, tracing off | 153.42 MiB | 154.54 MiB |

The old worker already avoided painting an unchanged lock frame. The measured saving comes from avoiding the request, worker wakeup and completion. The main thread continues its service poll and locker lifecycle checks. The Linux scheduler counters include every thread named strata-render. This experiment used llvmpipe. Physical GPU and display power were outside the measurement.

All 48 full-output lock checkpoints across the eight runs matched the reference colors, including callback-only commits, repaint, reconfiguration at 125% and removal. The desktop client received its outstanding callback after unlock. The host capture combined the two halves of the output with the pointer on the opposite half to exclude the Weston cursor from the comparison.

### Frame callbacks on an unchanged lock surface

A Wayland locker requested its next callback immediately after the previous one, without attaching a buffer or damaging any pixels. Each recording exercised 60 callbacks on a fullscreen SHM surface, 60 with two overlapping synchronized children and 60 after reconfiguring the output to 125%. Two recordings per build and trace mode compared the previous and revised dispatch paths on a 1280 × 720 nested Weston output with llvmpipe. Each comparison ran in previous, revised, revised, previous order.

| Measurement | Previous | Revised |
| --- | ---: | ---: |
| Worker completions during 360 callback-only commits, queue tracing on | 360 | 0 |
| Median process CPU per callback, queue tracing off | 13.798 ms | 0.155 ms |
| Median render-thread CPU per callback, tracing off | 0.995 ms | 0.000 ms |
| Median interval between Wayland callback timestamps, tracing off | 43 ms | 17 ms |
| Median process PSS, tracing off | 154.27 MiB | 154.09 MiB |

CPU measurements cover the compositor process, including its software GLES driver threads. Each batch's total CPU time was divided by its callback count before taking the median across six batches per build. Callback intervals use compositor timestamps at millisecond resolution. The revised scheduler delivered every callback at the output timer's cadence. Moving or restacking a child with no new attachment, damaging its existing buffer, replacing the root pixels and detaching both children all produced new frames. The full-output RGB comparisons also covered the black frame after removal and the mapped desktop client's return after unlock.

A separate Linux 7.3.6 VKMS guest exercised the native DRM path with 60.317 and 56.250 Hz virtual controllers mirrored at 800 × 600. The test build invoked the normal private locker launcher after output initialization. Each of three batches delivered 18 callbacks with zero render requests and zero additional KMS flips. Visible edits produced native frames. Ten locked images on each head matched the RGB reference and kernel CRC, the unlocked desktop returned on both heads and teardown restored the prior DRM state. This test used QEMU and llvmpipe. It did not measure physical GPU time or display power.

### Redrawing a changed lock-screen widget

A Wayland locker alternated fresh buffers on two overlapping 64 × 48 logical widgets on a 1280 × 720 nested output. Each process ran 40 acknowledged updates at 100% scale and another 40 at 125%. The same preview binary ran with forced whole-output redraws and with normal damage tracking. For each tracing mode the order was full, partial, partial, full. A separate run of the previous binary is included in the evidence archive.

| Measurement per visible update | 100% full redraw | 100% partial | 125% full redraw | 125% partial |
| --- | ---: | ---: | ---: | ---: |
| Process CPU, ms | 12.94 | 1.83 | 13.61 | 1.76 |
| Render duration including submission, ms | 13.25 | 0.92 | 11.37 | 0.89 |
| Pixels damaged and repaired on the nested output | 921,600 | 3,072 | 921,600 | 4,800 |
| Process PSS at batch end, MiB | 159.1 | 158.7 | 157.9 | 157.5 |

CPU includes the compositor and its llvmpipe threads, measured from the Linux scheduler with tracing disabled. Each table entry is the median across two runs at that scale. Render duration uses each traced batch’s median elapsed time. Memory is endpoint PSS. The driver normally repaired just the current widget. A test shim that forced unknown EGL buffer age repaired all 921,600 pixels. Reporting a minimum known age of three repaired 4,800 pixels at 100% and 7,500 at 125% after warm-up. All three paths reproduced the full-output RGB reference.

Linux 7.3.6 VKMS mirrored two 800 × 600 controllers at 60.317 and 56.250 Hz. At each scale, each of 16 alternating changes reached both controllers. The partial path damaged 3,072 or 4,800 pixels in the retained target. Repairing the selected scanout DMA-BUF covered 4,800 or 7,500 pixels respectively. Updating and detaching hidden children produced zero flips. Both arms passed 60 primary-plane CRC checks each, including the 4000 K Night Light frames. The native fixture invoked the normal private locker at startup through a one-line test hook. These software-rendered tests cover correctness and CPU cost. Physical GPU time and power remain unmeasured.

### Uploading a scrolling Wayland document

A maximized SHM client scrolled a striped document within stationary gutters. At 100% it reported 65 adjoining eight-row bands, including a short final band. At 125% it reported 51 bands. The two builds received identical buffers and damage declarations. The comparison used a 1280 × 720 nested output with GLES on llvmpipe.

| Per scroll update | 100% previous | 100% revised | 125% previous | 125% revised |
| --- | ---: | ---: | ---: | ---: |
| GLES subimage uploads | 65 | 1 | 51 | 1 |
| Source texels uploaded | 495,360 | 495,360 | 313,344 | 313,344 |
| Output pixels damaged | 495,360 | 495,360 | 495,496 | 495,496 |
| Process CPU, ms | 19.33 | 18.67 | 18.21 | 17.92 |
| Process PSS at batch end, MiB | 149.9 | 150.5 | 146.6 | 146.1 |

The one-rectangle control already needed one upload. Its median process CPU was 17.42 and 16.05 ms per update in the previous and revised builds at 100%, and 18.38 and 21.51 ms at 125%. Four separated strips still required four uploads totaling 1,200 texels. CPU includes Mesa driver threads and comes from four trace-free sample intervals per build and scale. Individual sample times varied. The GL calls were counted separately using a test-only tracer.

Joining adjacent damage before recording the commit also reduced the allocator-requested storage for a 16-commit band history. The 100% fixture used 18,224 bytes before and 1,328 after. At 125% the figures were 14,640 and 1,328 bytes. Single rectangles and four separated rectangles used 1,328 bytes in both versions. This is an isolated allocator measurement. Endpoint PSS above covers the whole compositor.

Across 100%, 125% and 175% scale, 51 nested client images matched the full-redraw control byte for byte, including the gutters and the return to the initial scroll position. Linux 7.3.6 VKMS ran the production preview compositor at 800 × 600 on two mirrored virtual controllers at 60.317 and 56.250 Hz. Five phases per policy and scale passed 40 primary-plane CRC checks. The guest also verified restoration of the original DRM state. Physical GPU time, power and application-specific scrolling behavior remain unmeasured.

### Automatic scale on native and nested outputs

A maximized GTK4 client painted a 96 × 72 logical rectangle and recorded GDK layout and scale changes while Strata switched from automatic to 150% and back. The client stayed open for each three-step sequence. The Wayland traces contain the fractional surface preference and the rounded-up integer output scale.

| Output at automatic scale | Automatic | GTK client size in logical pixels | At 150% | After returning to automatic |
| --- | ---: | ---: | ---: | ---: |
| Nested 1280 × 720 host at 100% | 100% | 1280 × 688 | 150% | 100% |
| Nested 1280 × 720 host at 200% | 200% | 640 × 328 | 150% | 200% |
| VKMS 1024 × 768 with a 150 × 110 mm primary | 133⅓% | 768 × 544 | 150% | 133⅓% |
| Same mirror group with an unknown-size primary | 100% | 1024 × 736 | 150% | 100% |

The six nested captures showed the rectangle at 96 × 72, 144 × 108 or 192 × 144 device pixels. On VKMS, both heads produced identical images in all six states. All twelve primary-plane captures matched the kernel CRCs. The rectangle edges stayed within two device pixels of the projected logical bounds. Both native runs restored the original DRM state.

A separate comparison against a C transcription of Mutter 51.1’s fractional scale policy agreed on all 10,156 mode and physical-size inputs. Strata calculates the density when it opens the native output. The GTK and compositor runs used llvmpipe. Physical monitor metadata, hardware rendering costs and independent extended-desktop scales remain unverified by this fixture.

### Wayland surface creation and release

A core Wayland client created bare surfaces in batches of 256 requests per round trip, kept the full set live for a memory sample, then destroyed it. Each sample used a fresh nested compositor. The table gives the median of four runs per build, scale and negotiated protocol version. PSS is the change from the connected client before allocation. CPU is dispatch-thread scheduler time for the whole batch.

| Surfaces | Scale | Build and client version | Live PSS increase, MiB | Creation CPU, ms | Release CPU, ms |
| ---: | ---: | --- | ---: | ---: | ---: |
| 128 | 150% | Previous, v5 | 0.12 | 0.47 | 0.27 |
| 128 | 150% | Revised, v5 | 0.12 | 0.63 | 0.33 |
| 2,048 | 150% | Previous, v5 | 2.23 | 5.51 | 6.89 |
| 2,048 | 150% | Revised, v5 | 1.83 | 4.06 | 3.54 |
| 8,192 | 100% | Previous, v5 | 9.67 | 20.31 | 86.10 |
| 8,192 | 100% | Revised, v5 | 8.04 | 20.80 | 12.94 |
| 8,192 | 100% | Revised, v6 | 8.04 | 20.30 | 13.48 |
| 8,192 | 150% | Previous, v5 | 9.67 | 24.50 | 83.96 |
| 8,192 | 150% | Revised, v5 | 8.04 | 16.56 | 14.58 |
| 8,192 | 150% | Revised, v6 | 8.66 | 20.84 | 15.11 |

The previous compositor retained a vector and a separate hash set of surfaces. Destroying a surface traversed the vector. The revised compositor removes it by identity from a single hash set and allocates fractional preference state on demand. At 150%, each version 6 creation also sends one preferred integer scale event. The client received all 8,192 events per run. At 100% the protocol default applied and it received zero.

Across two nested host scales and both primary connector orders on mirrored VKMS, 18 GTK4 client-area captures matched the previous build byte for byte. Both virtual controllers’ CRCs matched their twelve saved primary-plane images. The regression tests also cover late fractional bindings, rebinding after destruction, and abrupt disconnection with identical object numbers on two clients. These runs used llvmpipe and measured protocol handling on the CPU.

### Unassigned surfaces on a settled desktop

A maximized Wayland client kept its last pixels on screen while a second client performed 24 operations per batch at 25 ms intervals. Each batch included a protocol round trip after each operation and a 160 ms settling period. Two runs per build collected the frame and queue traces. Six separate runs per build measured compositor CPU with tracing disabled. Both builds used the same 1280 × 720 nested output and Mesa llvmpipe.

| Operation | Previous render requests, both runs | Revised requests, both runs | Previous process CPU, ms | Revised process CPU, ms |
| --- | ---: | ---: | ---: | ---: |
| Round trips only | 0, 0 | 0, 0 | 5.56 | 4.06 |
| Commit an empty surface | 7, 7 | 0, 0 | 6.31 | 4.45 |
| Commit an 8 × 8 SHM buffer | 24, 24 | 0, 0 | 10.92 | 4.76 |
| Create and destroy a surface | 24, 24 | 0, 0 | 12.29 | 6.51 |
| Disconnect a client with a committed surface | 24, 25 | 0, 0 | 14.37 | 8.84 |

The previous worker already found zero damage and skipped all host submissions. Avoiding its requests also removed the corresponding scene and callback collection work on dispatch. The table reports median scheduler CPU across all compositor threads for the entire interval, including background activity. The median endpoint PSS during the buffer batch was 113.29 MiB before and 113.28 MiB after. The six disconnect batches ranged from 11.43 to 15.79 ms before and 6.16 to 26.34 ms after.

All 16 nested screenshots matched the previous build. A SHM client attached its green buffer and requested a callback before assigning a subsurface role. The parent stayed unchanged until the child became visible, then the callback arrived and the green pixels appeared. Moving and removing that child and a popup produced the expected bounds. A subsequent visible edit still repainted the original window.

On Linux 7.3.6 VKMS, two 800 × 600 controllers at 60.317 and 56.250 Hz mirrored a 125% desktop. Twelve operations per batch produced zero render requests and zero flips across all four batches. Sixteen primary-plane images matched their kernel CRCs, including the original window’s return after a foreground process exited following a new paint. The guest verified DRM-state restoration. Physical GPU time and power remain unmeasured.

## Frame callbacks from captured client surfaces

On the dispatch thread, Strata captures each unique desktop or preview window with its popups and uses the mapped surfaces in those snapshots for callback boundaries and visibility IDs. A window with no pending callbacks skips ID collection. An unchanged visible client still needs a render completion to establish visibility and pace callbacks.

A private Wayland test used a mapped root and 144 synchronized children, each child requesting a frame callback. The timer covered the tree snapshot, marker and ID collection, and destruction of the temporary data. The values below are medians across nine processes, each running 80 pairs in alternating order.

| Collection strategy | Previous separate walks (µs) | Candidate (µs) |
| --- | ---: | ---: |
| Visitor in the application | 52.99 | 66.64 |
| Visitor in the renderer dependency | 52.77 | 66.13 |
| Iterate the captured surfaces | 52.43 | 42.76 |

The two visitor variants regressed. The shipping version builds the full render snapshot first, then reads callback boundaries in capture order without recursively walking the live compositor tree again. This reduced the measured collection cost by 18.5%. The test also checked that all 144 children received their timestamp, and replaying the same markers delivered zero additional callbacks.

The nested session used the previous and revised preview builds under 1280 × 720 Weston and Mesa llvmpipe. Each CPU result is the median of six 40-round batches across two untraced processes per build. Process CPU includes all compositor and Mesa workers. PSS is measured at each batch endpoint.

| Unchanged client | Previous CPU (ms/round) | Revised CPU (ms/round) | Previous dispatch (ms/round) | Revised dispatch (ms/round) | Previous / revised PSS (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Root only | 0.533 | 0.456 | 0.405 | 0.298 | 112.95 / 112.72 |
| Root with 144 children | 1.068 | 1.084 | 0.690 | 0.718 | 112.90 / 112.62 |
| 72 synchronized child callbacks | 2.332 | 3.434 | 1.688 | 2.363 | 113.05 / 112.74 |

In the traced revised session, median render-worker wall time on unchanged callbacks was 42.5 µs for one surface, 240 µs for a root callback with 144 children, and 394.5 µs for the 72-callback case. Timing intervals start on the render worker after dispatch has captured the surfaces.

The initial whole-compositor runs showed higher CPU with 72 child callbacks. A separate eight-session trial repeated that workload with Strata on CPUs 1–2 and the host and clients on CPUs 0 and 3. Each process measured three batches of 24 rounds after warm-up, for 20,736 completed callbacks per build. The median of the four process medians was 1.804 ms/round before and 1.699 ms/round after. The individual process medians were [1.84, 1.927, 1.684, 1.768] and [1.701, 1.697, 3.883, 1.671] ms/round. Median PSS was 109.80 and 109.63 MiB. The end-to-end measurements include client commit handling, visibility and scheduling. The 18.5% reduction applies specifically to collection of the snapshot and callback boundaries.

All 19 nested image pairs were pixel-identical between builds. The unchanged callback workloads produced zero host buffer submissions. Covered windows stopped receiving callbacks, a visible switcher thumbnail resumed them, and partial coverage and reveal preserved delivery.

On Linux 7.3.6 VKMS the production KMS path mirrored a 125% desktop to two 800 × 600 controllers at 60.317 and 56.250 Hz. Eight unchanged root rounds and eight unchanged rounds with 72 child callbacks each required zero additional flips. A separate eight-round cycle changed stacking, opaque regions, attachments and content. All 18 primary-plane readbacks matched their kernel CRCs and both controllers agreed at every checkpoint. The guest restored the previous DRM state. Physical GPU timing, scanout latency and power remain unmeasured.

## Wake the output for synchronized child callbacks

A mapped client requested callbacks on 72 synchronized children, then applied them with a parent commit that requested no callback and changed no pixels. Previously the handler recorded the child revisions but suppressed their output wake. The empty parent commit left the renderer waiting for the next 100 ms service poll. Strata now combines applied client redraw requests until the end of Wayland dispatch. The existing per-output visibility and pacing checks release the completed callbacks.

The nested profiler announced four output rates to Strata. It measured when the client received all 72 callbacks, using two 1.2-second samples per rate. The Weston host used llvmpipe.

| Announced rate | Previous median interval | Revised median interval | Revised p95 interval | Revised median render-worker time |
| --- | ---: | ---: | ---: | ---: |
| 30 Hz | 99.96 ms | 33.44 ms | 39.98 ms | 251 µs |
| 60 Hz | 101.38 ms | 16.75 ms | 26.34 ms | 233 µs |
| 120 Hz | 101.74 ms | 8.38 ms | 8.85 ms | 170.5 µs |
| 59.94 Hz | 100.00 ms | 16.77 ms | 29.24 ms | 238 µs |

The revised traced intervals produced zero host submissions. A separate fixed-work trial ran the parent-only and 72-child workloads on the same 145-surface window, with fixed CPU placement. Each result gives the median of four process medians for CPU, and median endpoint PSS across twelve batches. Each build completed 288 measured rounds per workload.

| Callbacks requested per round | Previous / revised CPU (ms per round) | Previous / revised elapsed (ms per round) | Previous / revised PSS (MiB) |
| --- | ---: | ---: | ---: |
| One on the parent | 0.912 / 0.788 | 16.60 / 16.59 | 109.40 / 109.56 |
| One on each of 72 children | 1.919 / 0.974 | 99.94 / 16.56 | 109.55 / 109.64 |

A client that immediately asks for its next callback now does more rounds per second. Dividing the median per-round CPU cost by the median elapsed interval gives about 1.9% of one CPU core before and 5.9% after during this continuously active child workload.

All 24 nested image pairs matched between builds. Holding each synchronized child transaction before the parent commit preserved the previous pixels across the service poll. The eleven holds produced 0 revised render evaluations and zero submissions. Releasing the parent delivered all callbacks, and the coverage cycle produced 7 host submissions. A separate protocol test held a child DMA-BUF on an acquire barrier and observed the redraw request only after readiness. The visibility replay still withheld callbacks for covered windows and resumed them for a live preview or reveal.

Linux 7.3.6 VKMS mirrored an 800 × 600 desktop at 125% to 60.317 and 56.250 Hz controllers. The median guest interval was 32.23 ms for 72 child callbacks and 18.01 ms for a parent callback across eight rounds each. Both unchanged workloads produced zero flips. The eight coverage rounds produced 6 flips. All 18 primary-plane images matched the previous build and the kernel CRC, and Strata restored the DRM state. The guest used QEMU software emulation. Physical presentation latency and power remain unmeasured.

## Parent-committed subsurface position changes

One 480 × 320 SHM window contained an 80 × 40 child. Both buffers were painted once. The client alternated the child's position, committed only the parent, and requested no frame callbacks during measurement. The 1280 × 720 nested output ran Mesa llvmpipe. Two processes per build made 60 moves each. Each table entry gives the median of the corresponding per-process statistics.

| Per move | Previous | Revised |
| --- | ---: | ---: |
| Time from parent command to observed frame submission, median | 99.43 ms | 16.21 ms |
| Same interval, p95 | 119.76 ms | 19.59 ms |
| Render-worker wall time, median | 2.30 ms | 1.26 ms |
| All compositor threads, CPU time | 5.55 ms | 2.50 ms |
| Endpoint PSS | 107.48 MiB | 107.29 MiB |
| Damaged pixels, median | 6400 | 6400 |

The original synchronous path could wait for the 100 ms service poll. Strata now requests an output update when the existing buffer-tree traversal finds a change in mapped geometry. The 6,400 damaged pixels cover the old and new 80 × 40 rectangles. The observer measures through a frame-trace write and a host-side polling interval. Physical presentation latency requires a separate measurement.

The earlier desynchronized path displayed (160, 96) as soon as the child committed, then left it there when the parent applied (224, 144). The revised screenshot stayed at (88, 64) until the parent commit and then moved directly to (224, 144). Six of eight image pairs matched every RGB pixel between builds. The two changed images correspond to those incorrect commit boundaries. Repeating the same position produced zero host submissions. A private Wayland regression also exercised a synchronized parent held by its ancestor, multiple pending positions, a blocked DMA-BUF, destruction and recreation of a role, and a viewport-only geometry change.

The initial control, which overlapped a build, took 1.227 and 1.291 ms of CPU per round. A repeat after compilation and the guest had finished used four fixed-affinity processes per build. The unchanged 145-surface control took 1.032 and 1.066 ms of CPU per 72-callback round. The process medians ranged from 0.926 to 1.192 ms before and 0.901 to 1.569 ms after. Endpoint PSS was 109.70 and 109.62 MiB.

On Linux 7.3.6 VKMS, two mirrored 800 × 600 controllers at 60.317 and 56.250 Hz displayed a 125% desktop. All 16 primary-plane images had the expected child bounds and matched their kernel CRCs. Each of the three applied moves flipped once. Both child-only commits, a catch-up commit and an unchanged parent position produced zero flips. The guest restored its previous DRM state. The session ran under software emulation. Hardware power and timing remain unmeasured.

## Parent-committed subsurface stacking

A 480 × 320 SHM window contained two overlapping 128 × 96 children and a separate frame-callback probe. The test alternated which sibling was on top, sent the parent commit and observed the resulting submission on a 1280 × 720 nested Weston output using llvmpipe. Two processes per build each ran three 20-change batches after initial mapping. The table gives medians across processes. Each process used individual changes for latency, damage and render time and batch samples for CPU and PSS. The p95 row aggregates the two per-process p95 values.

| Per sibling-order change | Previous | Revised |
| --- | ---: | ---: |
| Parent command to observed submission, median | 99.56 ms | 16.26 ms |
| Parent command to observed submission, p95 | 103.70 ms | 18.83 ms |
| Render-worker wall time | 2.26 ms | 1.50 ms |
| All compositor threads, CPU time | 4.37 ms | 2.73 ms |
| Endpoint PSS | 107.43 MiB | 107.66 MiB |
| Output damage | 19,712 pixels | 19,712 pixels |

The previous build showed a changed order as soon as an unrelated child received a frame callback. In three held states it changed 5,120, 5,120 and 7,168 pixels too early. All six other full-screen image pairs matched exactly. The revised compositor issued one submission for each of the four applied order changes. The three pending orders and a canceled pair plus an adjacency no-op produced zero submissions. The current damage tracker still accounts for both sibling bounds when the relative order changes. Only 5,120 pixels visibly change for a simple sibling swap.

A separate fixed-affinity control used a 145-surface window with 72 child callbacks and no further restacks after mapping. Four processes in each build ran 72 measured rounds each. CPU time per round was 1.079 ms before and 1.084 ms after. Endpoint PSS was 109.33 and 109.52 MiB. A parent allocates the extra order tracking on its first stacking request. An effective request copies the current requested order once per changed parent commit. Additional requests reorder that pending vector in place. Blocked commits can retain distinct order snapshots until their transactions apply.

Linux 7.3.6 VKMS presented the same nine states on mirrored 800 × 600 controllers at 60.317 and 56.250 Hz with 125% scaling. Both primary planes matched their kernel CRCs at every checkpoint. Each applied order change produced one paired flip. DRM state was restored on exit. The private Wayland test checked rendering and pointer hits through synchronized parent commits, a blocked DMA-BUF acquire, a newly added sibling and replacement of a role on the same surface. Physical GPU execution and display power remain unmeasured.

## Output damage for adjacent layer swaps

The same nested SHM sibling fixture from the parent-commit sweep ran on a 1280 × 720 llvmpipe output. It alternated overlapping sibling order 240 times per build, with four fresh timing processes and equal process weights. Strata used CPUs 1 and 2 while the host and client used CPUs 0 and 3. The timed loop sends no callbacks. Output damage and render-worker times come from the submitted frame. CPU and PSS summarize 20-swap batches. The observer includes software composition, host submission and CSV polling.

| Measurement | Previous | Revised |
| --- | ---: | ---: |
| Output damage per swap | 19,712 pixels | 5,120 pixels |
| CPU per swap | 2.75 ms | 1.73 ms |
| Render-worker time, median | 1.41 ms | 1.07 ms |
| Parent commit command to observed submission, median | 16.21 ms | 16.11 ms |
| Same interval, p95 | 17.82 ms | 20.24 ms |
| Endpoint PSS | 107.71 MiB | 107.74 MiB |

Across independent processes the previous PSS medians ranged from 107.56 to 107.74 MiB. Three revised processes ranged from 107.56 to 107.86 MiB. The first revised process held 117.39 MiB across all three batches, including 53.59 MiB of anonymous mappings compared with about 45 MiB in the other processes. These samples do not identify an allocation site for the extra residency.

An adjacent swap now repairs the 80 × 64 intersection of the two 128 × 96 tiles. Before the change, the tracker damaged their combined footprint. Separating the tiles and exchanging them now produces zero submissions. The fourteen nested full-screen image pairs matched exactly. All 153,600 pixels of the window also matched the independent reference at every checkpoint in both builds. The final transaction repainted two exposed corners while exchanging siblings. It changed 5,276 pixels. The first implementation deferred the disjoint swap without updating the remembered order, which damaged 32,000 pixels when the tiles moved together again. Retaining the new slots without advancing buffer history brought that move back to 24,576 pixels. The public verifier reproduces these checkpoints with `--stack`.

The fixed-affinity callback-only control used four processes per build, each receiving 72 callbacks per round across 72 measured rounds. CPU time per round was 1.201 ms before and 1.231 ms after. Endpoint PSS was 109.36 and 109.45 MiB.

Linux 7.3.6 VKMS presented the scene at 125% on two mirrored 800 × 600 controllers at 60.317 and 56.250 Hz. The 125% sibling swap reduced output damage from 30,800 pixels to the 8,000 pixels that changed. With both corners repainted, 8,321 physical pixels changed and the revised filtered damage covered 8,431. A reused scanout buffer can still need a larger repair, including a full 480,000 pixels on its first use. Both outputs matched their kernel CRCs at all fourteen checkpoints in each build. The reference flipped both controllers on the disjoint swap. The revised compositor kept both controllers on the same framebuffer. Physical GPU bandwidth, timing and power remain unmeasured.

Thread CPU is scheduler runtime per 20-swap batch divided by 20. Memory groups sum proportional residency across VMAs with the same backing name at each batch endpoint. Anonymous mappings can include allocator arenas, buffers or JIT data. The two rankings are independent. Each uses the median of four process medians.

| CPU thread group | ms per swap | Memory mapping | MiB PSS |
| --- | ---: | --- | ---: |
| strata-render | 1.0305 | anonymous | 45.03 |
| dispatch | 0.3693 | compositor executable | 26.21 |
| llvmpipe workers | 0.2811 | libLLVM.so.19.1 | 21.05 |
| pump_events mon | 0.0547 | libgallium-25.0.7-2+deb13u1.so | 5.10 |
|  |  | memfd mappings | 3.52 |
|  |  | [heap] | 1.65 |
|  |  | libz3.so.4 | 0.52 |
|  |  | libstdc++.so.6.0.33 | 0.43 |
|  |  | libgio-2.0.so.0.8400.4 | 0.39 |
|  |  | libGLdispatch.so.0.0.0 | 0.38 |

## Output damage when subsurfaces become covered or visible

The 1280 × 720 nested llvmpipe client alternated a 128 × 96 child between behind its opaque parent and in front of a sibling. When a visible child disappears, the other render elements can acquire different numeric slots without crossing each other. The baseline charged their old and new footprints, including the background. The revised tracker verifies the unchanged group at the back and keeps its own content damage. This adds a linear check on changes in the visible layer count and uses the existing damage storage. Four fixed-affinity processes per build each ran 60 parent commits. The observer includes dispatch, software composition, host submission and trace polling. Results weight each process equally.

| Per visibility change | Previous | Revised |
| --- | ---: | ---: |
| Output damage | 921,600 pixels | 12,288 pixels |
| Compositor CPU per parent commit | 26.64 ms | 1.87 ms |
| Render-worker wall time, median | 25.11 ms | 1.19 ms |
| Parent command to observed submission, median | 57.09 ms | 16.22 ms |
| Parent command to observed submission, p95 | 69.11 ms | 17.98 ms |
| Endpoint PSS | 107.65 MiB | 108.70 MiB |

| Render phase, median per event | Previous | Revised |
| --- | ---: | ---: |
| Scene preparation | 245 µs | 140 µs |
| Composition | 8291 µs | 214 µs |
| Output | 7723 µs | 158 µs |
| Submission | 8709 µs | 630 µs |

Stage times are host wall-clock intervals. A software-rendered workload can spend CPU on other threads within those intervals.

All fourteen full-screen pairs matched exactly. When the green child first went behind its parent, the orange tile already covered 5,120 of its pixels. The 7,168 visible pixels changed within 12,288 pixels of reported damage. Restoring green above orange changed all 12,288. Ordinary adjacent swaps continued damaging 5,120 pixels, and exchanging disjoint layers continued to skip submission. All 153,600 client-window pixels matched the independent reference at each checkpoint.

The quiet 145-surface control used 72 child callbacks per round. Median CPU was 1.168 ms per round before and 1.075 ms after, with 109.33 and 110.56 MiB endpoint PSS. Full per-process samples, active thread groups and mapping-level PSS are in the evidence bundle.

On mirrored VKMS at 125%, each child footprint covered 19,200 physical pixels on an 800 × 600 output. Both visibility changes previously damaged 480,000 pixels and now damage 19,200. The kernel CRC and every pixel of both primary planes agreed between builds at all fourteen checkpoints. At initial client mapping and removal on exit, the revised trace recorded the 600 × 400 window footprint. The reference recorded the full output. Scanout-buffer repair still follows the selected buffer’s age. Physical GPU timings and power remain unmeasured.

The 145-surface coverage cycle also moved and reordered 72 translucent covers, detached and reattached 36 buffers, changed opacity hints and repainted the backing tiles. The reference and revised compositor produced identical full-screen images at all nine checkpoints.

The previous process medians ranged from 25.88 to 27.37 ms of CPU per change and from 107.51 to 107.76 MiB of PSS.

The revised process medians ranged from 1.82 to 2.03 ms of CPU per change and from 108.53 to 118.10 MiB of PSS.

Scheduler time in llvmpipe workers fell from 24.80 to 0.50 ms per parent commit. The compositor render thread used 1.33 and 1.06 ms. At batch endpoints, memfd-backed mappings accounted for 3.52 and 4.46 MiB of proportional residency. The largest revised process sample was the first process. Mapping totals do not identify individual allocation sites.

### Retained damage when a render element appears in several places

Three translucent 64 × 40 placements share a render identity on a 320 × 192 output. One placement changes generation before another. The sequence also removes a copy, moves a copy partly offscreen and leaves a mixed-generation scene still. Across eleven steps with one target and the same eleven with two rotating targets, the previous compositor diverged from a full repaint five times. Removing the last tile in a row left 2,560 stale pixels. Removing the clipped tile left 783. The revised tracker matched every RGBA pixel at all 22 checkpoints. A settled mixed-generation frame now requests zero repair on an up-to-date target. Moving a tile requires 4,608 pixels of repair on that target, down from 9,728.

The former tracker kept one content commit per identity and searched its old placements linearly. The revised tracker keeps the content commit with each placement, searches repeated identities by their ordered visible slot and checks for departed placements before processing framebuffer effects. A single placement uses direct lookup. Redrawing every surviving copy on an edit would also cover some of these cases but would submit additional work on unaffected copies, and the departed footprint still has to be repaired.

Elapsed microseconds per CPU damage evaluation on an unchanged scene are shown below. The pinned benchmark alternated four preview processes per build. Each process median covers five batches of 256 calls after warm-up. No draws were submitted in these batches.

| Visible placements | Shared ID before | Shared ID after | Distinct IDs before | Distinct IDs after |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 0.159 | 0.161 | 0.161 | 0.162 |
| 16 | 1.336 | 1.277 | 2.293 | 2.177 |
| 128 | 29.604 | 11.018 | 18.393 | 16.885 |
| 512 | 394.197 | 52.010 | 71.958 | 72.963 |
| 1,024 | 1,537.277 | 112.103 | 149.127 | 147.767 |

Across the entire fixture the median process CPU was 2.898 s before and 0.549 s after. Median peak sampled PSS was 1.80 and 1.88 MiB. At 1,024 placements of one identity, the old process medians ranged from 1,518 to 1,675 µs and the revised medians from 106 to 114 µs. Native desktop scenes typically have far fewer repeated placements.

A nested 1280 × 720 shell showed a mapped Wayland window while a three-finger swipe drew the wallpaper in two workspace positions. All seven full-screen checkpoints agreed between builds. Reversing to the same offset reproduced the exact earlier frame. Cancelling the swipe and returning from the next workspace both reproduced the initial frame.

The quiet 145-surface control measured 72 Wayland callbacks per round. Across eight processes per build, median CPU rose from 1.122 to 1.295 ms per round. The first four-process run measured 1.156 and 1.431 ms, and the reversed-order repeat measured 1.112 and 1.169 ms. The combined process medians ranged from 1.002 to 1.726 ms before and 0.991 to 2.632 ms after. Median round duration was 16.59 and 16.62 ms, with endpoint PSS of 110.59 and 110.52 MiB respectively. The shared-ID tracker speedup did not carry over to this callback workload.

The normal KMS client test exercised subsurface changes on two virtual 800 × 600 outputs at 125% scale. Across 14 checkpoints all 28 revised primary readbacks matched the preceding build and their controller CRCs. Both builds reported the same damage and scanout-buffer repair from client mapping to exit. The virtual displays and nested host used llvmpipe. Physical GPU latency and power remain unmeasured.

### Settled placement lookup and fixed-round client profiling

The output tracker counts exact visible-slot matches while resolving each placement’s own content damage. Once all prior slots match, there is no old footprint to retire. Repeated elements that occupy consecutive slots use direct indexing. Interleaved placements use the ordered search.

Four alternating, CPU-pinned processes per build evaluated each settled damage-tracker workload in five batches of 256 calls after warm-up. Each entry is the median of the four process medians. These timings exclude GLES draws. At 16 shared placements the process medians ranged from 1.225 to 1.476 µs before and 1.058 to 1.820 µs after.

| Visible placements | Distinct IDs before (µs) | Distinct IDs after (µs) | Shared ID before (µs) | Shared ID after (µs) |
| :--- | ---: | ---: | ---: | ---: |
| 1 | 0.163 | 0.145 | 0.163 | 0.142 |
| 16 | 2.131 | 1.817 | 1.287 | 1.368 |
| 128 | 18.240 | 14.424 | 11.785 | 7.754 |
| 512 | 73.158 | 63.601 | 52.673 | 32.258 |
| 1024 | 146.982 | 132.075 | 110.507 | 64.181 |

A separate experiment collected callback markers inside tree traversal, saving one surface lock acquisition per retained attachment. In a dispatch-only fixture with 145 mapped surfaces, that implementation took 65.510 µs and the previous implementation took 42.267 µs. End-to-end CPU with 72 child callbacks per round was 1.084 ms versus 1.005 ms. Strata keeps its existing callback collector, which reads the retained mapped surfaces after capturing the tree.

In the shipping comparison using that same callback collector in both builds, the median time to capture the tree, collect callback boundaries and build render IDs was 42.173 µs before and 42.201 µs after. The separate-traversal control was 51.834 and 51.861 µs. Each of four processes per build alternated the two capture methods 80 times.

The nested callback control used eight processes per build in two opposite orders. Each process ran three batches of 24 rounds after warm-up. A 145-surface client received 72 child callbacks per round. Total compositor CPU was 1.079 ms per round before and 1.062 ms after. Dispatch used 0.828 and 0.833 ms, and the render thread used 0.248 and 0.219 ms. Medians of the thread groups are calculated independently. The process medians of total CPU ranged from 1.030 to 1.246 ms before and from 0.980 to 1.193 ms after. Median round duration was 16.59 and 16.57 ms, with endpoint PSS of 110.59 and 110.59 MiB.

The source profiler’s new fixed-round mode verified 3,456 child callback deliveries across 48 rounds with zero submitted frames during those samples. A separate burst trace recorded 42 individual callbacks across six rounds. Damage and timed-idle modes were also replayed.

All 22 retained GLES frames matched their full paints. Seven workspace gesture checkpoints matched the previous shell. The normal Wayland client fixture verified fourteen stacking checkpoints against independent window images and thirteen further child, popup and role-change checkpoints against expected bounds. The production KMS path produced 28 matching primary readbacks and kernel CRCs on two 800 × 600 virtual mirrors at 125% scale. Damage and scanout-buffer repair from the first client map through exit agreed between builds. The nested compositor and virtual displays used llvmpipe. Physical GPU latency and power remain unmeasured.

#### Largest CPU and heap owners in the nested client run

The 100 Hz CPU recording includes compositor startup, initial mapping, 627 callback-only rounds and the short interval after the window closes. Each of its 129 sampled stacks is charged once to its nearest resolved Strata frame, or to its leaf when no project frame resolves. A second process recorded the live allocation stacks at the eight-second checkpoint while the same 145-surface client was mapped. These are allocator bytes from the profiling interval. PSS is reported separately above. Small differences between CPU sample counts can change the order of neighboring entries.

| Rank | CPU owner | Samples | Live heap owner | MiB |
| ---: | --- | ---: | --- | ---: |
| 1 | `strata_shell::main` | 41 (31.78%) | `<strata_shell::presentation::Host>::graphics` | 35.44 |
| 2 | `<strata_shell::wallpaper::Wallpapers>::new` | 12 (9.30%) | `<strata_shell::effects::Blur>::new` | 12.89 |
| 3 | `<strata_shell::presentation::Host>::graphics` | 9 (6.98%) | `<strata_shell::wallpaper::Wallpapers>::new` | 9.01 |
| 4 | `<strata_shell::effects::Blur>::update` | 9 (6.98%) | `<strata_shell::scene_motion::Stage>::draw` | 7.27 |
| 5 | `<strata_shell::client_scene::WindowContent>::prepare` | 6 (4.65%) | `<strata_shell::scene_motion::Stage>::prepare` | 3.52 |
| 6 | `<strata_shell::presentation::Graphics>::submit` | 5 (3.88%) | `<strata_shell::effects::SceneElement as smithay::backend::renderer::element::RenderElement<smithay::backend::renderer::gles::GlesRenderer>>::draw` | 1.70 |
| 7 | `anonymous / JIT code` | 5 (3.88%) | `<strata_shell::client_scene::WindowContent>::prepare` | 1.37 |
| 8 | `<strata_shell::app_session::Session>::start` | 5 (3.88%) | `strata_shell::main` | 0.74 |
| 9 | `<strata_shell::client_scene::ClientScene>::capture` | 5 (3.88%) | `<strata_shell::effects::Blur>::update` | 0.59 |
| 10 | `<strata_shell::render_thread::Render>::dispatch` | 5 (3.88%) | `strata_shell::output_session::init_output` | 0.33 |

The evidence bundle also ranks bytes allocated between the four- and eight-second checkpoints, including allocations freed in that interval. The bundle includes the symbol names used to reconstruct all three rankings from the original stack records.

### Allocation traffic in client capture and desktop composition

In the previous heap profile, 50,205,960 bytes under the effects update came from growing the desktop element vector. Another 51,186,080 bytes grew the vector of immutable client surface nodes. Both totals cover four seconds of callback-only activity, including allocations released in that interval.

The desktop and workspace-slide paths now reuse an empty element vector owned by the output render worker. Scene construction and error returns retain the normal attachment lifetimes. Dispatch reserves node storage on the first mapped node using the previous capture size for that root. A full tree traversal to count the nodes would add work even when the shape stays stable. The per-root hint uses one number and each in-flight snapshot keeps its own node list.

Four fresh processes per build alternated on a 1280 × 720 nested desktop with blur disabled and a fixed clock. Each process measured 96 completed rounds after four warm-ups. Each round delivered 72 callbacks from a 145-surface client. The cadence recorder requested two heap checkpoints from the running shell, with the client mapped throughout. The table shows the median of the four process results.

| Metric | Previous | Revised |
| --- | ---: | ---: |
| All tracked allocations (KiB per round) | 683.33 | 313.25 |
| Effects update (KiB per round) | 230.96 | 16.86 |
| Client capture (KiB per round) | 218.55 | 62.57 |
| Window texture preparation (KiB per round) | 64.57 | 64.57 |
| Outstanding tracked heap at sample end (MiB) | 81.74 | 81.87 |

Without heap instrumentation, eight nested processes per build ran three batches of 24 rounds in two opposite orders. Median compositor CPU per round was 1.155 ms before and 1.072 ms after. Process medians ranged from 0.964 to 1.455 ms and from 0.979 to 1.683 ms respectively. Median round duration was 16.59 and 16.58 ms. Endpoint PSS was 110.57 and 110.48 MiB. The live heap, cumulative allocations and proportional residency cover different resources.

A separate frame-traced replay measured three 24-round batches per process in four alternating processes per build. Across 288 previous and 288 revised evaluations, both runs submitted zero frames. Median render-worker evaluation time was 176.2 µs before and 168.5 µs after. The corresponding scene stage was 175.0 and 167.5 µs. These wall-clock measurements include scheduler delays.

All nine full-screen client-coverage images and seven workspace gesture images agreed between builds. Fourteen overlapping tile images matched an independent window paint model. A further thirteen checkpoints verified subsurface and popup bounds. Mirrored Linux 7.3.6 VKMS outputs at 125% scale produced 28 matching 800 × 600 primary-plane readbacks with matching kernel CRCs. Damage and scanout-buffer repair from client mapping to removal were unchanged. These runs used llvmpipe. Physical GPU timing and power remain unmeasured.

### Sharing prepared element storage across client windows

One preceding 96-round capture attributed 6,347,520 bytes to reserving a vector for the 145 imported elements of a single window. The per-surface texture cache already handled steady attachments. Sharing element storage across windows on an output removes the recurring reservation while preserving texture import retries, attachment release and Wayland damage semantics.

Each build ran twice with heap checkpoints around exactly 96 rounds of 72 child callbacks. Both ends of the interval used the same mapped tree. A separate timing pass alternated four processes per build, each with three batches of 24 rounds. Each shell used cores 1 and 2 on a 1280 × 720 nested Weston display running llvmpipe, with a fixed panel clock and blur disabled. The frame trace used another four processes per build.

| Metric | Previous | Revised |
| --- | ---: | ---: |
| Tracked allocations per round (KiB) | 314.59 | 248.51 |
| Allocations charged to window preparation per round (KiB) | 64.57 | 0.00 |
| Outstanding heap at the second checkpoint (MiB) | 81.92 | 81.94 |
| Endpoint PSS with the normal allocator (MiB) | 110.55 | 110.38 |
| CPU per round, median (ms) | 1.049 | 1.043 |
| CPU per round, range of process medians (ms) | 0.999–1.068 | 0.903–1.311 |
| Elapsed time per round (ms) | 16.54 | 16.56 |
| Render worker per unchanged evaluation (µs) | 174.8 | 150.2 |

The traced runs saw 288 evaluations before and 288 after. Both had zero submitted frames and zero output repair during the measured rounds. The evidence bundle includes the allocation stacks, live-heap rankings, per-thread CPU and individual frame times. CPU results on this software renderer describe this fixture and host.

The new multi-window verifier matched all eight full frames, including removal of a middle window with 144 child surfaces, complete occlusion by a maximized window, and restoration of the underlying windows. Nine client coverage captures and seven workspace swipe captures matched the previous build. Another 27 checkpoints verified child positioning, independent stacking colors and popup role changes. The normal native backend reproduced 28 mirrored VKMS readbacks at 125% scaling with matching kernel CRCs and the same repair history from client mapping to removal. Physical GPU timing and power remain unmeasured.

### Committing synchronized Wayland subsurfaces

In a preceding 96-round heap recording, 3,096,576 bytes went to copying the child list during surface commits. The transaction path also grew temporary per-child surface vectors and created shared transaction handles. Each pending transaction had one owning surface, and the parent already held the mutex protecting its child list during recursion. Dispatch now borrows the children while holding that mutex and moves each child's transaction into its parent. The first surface serial fits inline. Blockers and additional surface serials can still grow on demand.

Two nested workloads used the normal Wayland and GLES entry points on a private 1280 × 720 Weston desktop with llvmpipe, blur disabled and a fixed clock. The wide tree delivered 72 callbacks each round across 145 mapped surfaces. The single floating surface delivered one callback per round. For each workload, two processes per build bracketed 96 completed rounds with heap checkpoints, in reference, revised, revised, reference order. Heap bytes include allocations freed during the interval. Separate uninstrumented runs used two opposite alternating orders on the wide tree, with eight processes per build and three 24-round samples per process. A further four processes per build recorded frame times.

| Metric | Previous | Revised |
| --- | ---: | ---: |
| Wide tree, allocated KiB per round | 248.50 | 181.12 |
| Wide tree, allocations per round | 713.6 | 426.8 |
| Wide tree, KiB charged to the compositor main loop per round | 118.82 | 50.09 |
| Wide tree, child list copying within commit (KiB per round) | 31.75 | 0.00 |
| Single surface, allocated KiB per round | 7.79 | 7.65 |
| Wide tree, outstanding tracked heap (MiB) | 81.87 | 81.92 |
| Wide tree, endpoint PSS (MiB) | 110.42 | 110.46 |
| Compositor CPU per wide-tree round (ms) | 1.723 | 1.049 |
| Range of process CPU medians (ms) | 1.039–3.066 | 0.878–2.190 |
| Elapsed time per wide-tree round (ms) | 16.63 | 16.69 |
| Render worker per unchanged evaluation (µs) | 178.0 | 164.2 |

The wide-tree frame traces recorded 288 previous and 288 revised evaluations with zero submissions, current damage or repair. The offline report includes per-process ranges, per-thread CPU usage and the ten largest allocated and live heap owners in each workload. Symbolized stacks distinguish the compositor main loop from the underlying Smithay commit operations charged to it.

A real Wayland test delayed two synchronized siblings on independently controlled DMA-BUF acquire events. The first parent transaction and a subsequent commit stayed pending while an unrelated surface mapped. Releasing only one sibling kept the group blocked. Releasing both applied the newest parent buffer and both child buffers. Existing stacking, popup, workspace, callback, lock and role tests also ran. Twenty-four nested full-frame captures and 28 mirrored VKMS readbacks matched the previous renderer. The two virtual outputs reproduced the kernel CRCs and repair history at 125% scaling. Physical GPU latency and power remain unmeasured.

### Fragmented GLES draws on hosts without instancing

A custom pixel shader on the previous fallback submitted every damaged rectangle in one `glDrawArrays`. Its static vertex buffer held ten quads. On llvmpipe, a 257-rectangle shader painted 50 of 1,284 expected pixels. Solid, texture and atlas draws already split the input into groups of ten. All four paths now share bounded rectangle submission. The fallback buffer holds 64 quads and costs 3,072 bytes per renderer, up from 480 bytes. Instancing uses its existing 32-byte quad.

| 257-rectangle fallback draw | Previous GL calls | Revised GL calls | Previous µs | Revised µs |
| --- | ---: | ---: | ---: | ---: |
| Solid | 26 | 5 | 95.0 | 85.1 |
| Texture | 26 | 5 | 124.8 | 99.9 |
| Atlas | 26 | 5 | 113.0 | 106.9 |
| Pixel | 1 | 5 | invalid pixels | 90.4 |

The table uses single-worker llvmpipe with a 96 × 96 target. Each sample times 128 submissions through `glFinish`, divided by 128. Five samples per case followed a warm-up in each of four processes per build. The builds ran in two opposing alternating orders. A separate instrumented run counted actual GLES calls. Each instanced case used one draw. The original pixel shader’s timing is omitted wherever it produced incorrect pixels. The raw timing CSVs cover single rectangles and the 11-, 65- and 257-rectangle cases. The 64-quad limit trades 2,592 extra static bytes on fallback renderers for fewer submissions under fragmented damage. The software timings vary by draw path and process. They do not establish a hardware speedup.

Across 224 complete-image comparisons, each revised draw matched the same regions submitted individually. An independent area check covered empty damage, batch boundaries and tails. Another 112 comparisons passed on a negotiated GLES 2 device with instancing disabled. The nested launcher first requests GLES 3 and retries a compatible GLES 2 configuration on version or pixel-format failure. GLES 2 reads into owned memory on capture and uses unsized color texture formats. GLES 3 keeps asynchronous pixel buffer readback. Mapping uses the byte length of the requested format, including eight bytes per RGBA16F pixel.

At 100% output scale, all eight nested window-stack images matched the previous desktop on both GLES paths. At 125%, the keyboard opened Quick Settings and the calendar, advanced date focus and closed the popup. The two backends produced identical inspector trees. Differing RGB pixel counts across the popover captures were calendar 10, calendar-next 10, quick 3. The largest channel difference was 1 on the 0–255 scale. The shell screenshot shortcut matched the external desktop capture on both paths. On the GLES 2 compositor, the standalone Relm4 Settings window accepted remote Power and Appearance requests, reused the same libadwaita window and opened its weather gallery. GTK reported its OpenGL renderer for the Wayland surfaces. In a VM, the native backend reproduced 28 mirrored VKMS readbacks, their kernel CRCs and the damage and repair sequence. Physical GPU frame times, driver overhead and power remain unmeasured.

### Clipped surface draws, lock timestamps and output cadence

Lock repair, window capture and shell previews know which rectangles they need to draw. They previously asked Smithay to return another damage report and discarded it. They now use a draw-only entry point that shares clipping, occlusion and painter order with the reporting entry point. This removes the temporary rectangle lists and their merges from these three paths. The reporting API still returns the same regions to its callers.

A recording frame checked both damage reports and all draw commands for 1,024 generated stacks. In a separate 145-element stack, eight repair rectangles issued the same 100 draws. Allocation requests fell from 18,928 to 14 and requested bytes from 2,234,024 to 11,672. With a single repair rectangle the change was smaller, from 15 allocations to 14 and 11,576 bytes to 11,560. These are allocator requests per helper invocation. The retained image and texture allocations are outside that count.

The nested client replay used llvmpipe, three available CPU cores, four fresh processes in old/new/new/old order and 80 changing locker callbacks per scale per process. The table shows the median of the two process runs per build. CPU and elapsed time are milliseconds per callback. PSS is the end-of-batch process sample.

| Scale | Build | Render CPU ms | Process CPU ms | Elapsed ms | PSS MiB |
| --- | --- | ---: | ---: | ---: | ---: |
| 100% | old | 1.37 | 2.14 | 16.88 | 158.6 |
| 100% | new | 1.97 | 2.80 | 16.71 | 159.1 |
| 125% | old | 2.38 | 3.48 | 16.83 | 157.4 |
| 125% | new | 2.18 | 3.00 | 16.85 | 157.9 |

The ordinary locker has a small surface tree. Its two-run CPU and PSS measurements are too variable to establish a general end-to-end saving. The allocation result applies to fragmented repairs on larger stacks. The instrumented nested run resolved all 53 lock submissions. The previous recorder resolved none of its 53 lock submissions. On the revised run the median lock GLES timeline was 1.14 ms and the 95th percentile was 79.96 ms. These values include command-stream gaps on llvmpipe. All 25 images taken while locked were pixel-identical to the preceding build. The two unlocked desktop captures differed only in the panel clock. The overlapping window, its two captured stacking states and the overview matched across all pixels at 125% scale with a fixed clock.

A mirrored native VKMS replay confirmed 14 atomic presentations, including six composited DMA-BUFs with matching timer samples, two direct presentations and six overlay presentations. The recorder classified all eight plane-only presentations as GLES bypasses. Both controller CRCs and their reconstructed pixels matched at each of 12 stages. Vblank sequences measured 60.317 and 56.250 Hz while the scripted workload presented 0.215 new images per second on each controller. The separate idle recorder confirmed one flip and emitted no interval or rate estimate. The virtual modes exercise kernel events and routes. Physical GPU costs, display latency, power and independently extended output timing need separate measurements.

### Independent native output workers on a shared DRM card

The VKMS test used two active CRTCs on one Linux 7.3.6 DRM card. Separate GLES workers presented different images at 1024 × 768 and 800 × 600. Kernel sequence numbers confirmed refresh rates of 60.004 and 56.250 Hz. Both workers ran concurrently, used independent scanout buffers and submitted 96 frames per controller on each transfer path. After the first two buffer fills, every 48 × 32 marker change repaired 1,536 pixels on its own output.

The framebuffer reader checked the full scanout image and the kernel CRC on each controller for both transfer paths. The capture stops both workers briefly so that the two observations refer to the same image. Earlier uninterrupted samples sometimes read the original framebuffer’s CRC after the worker had already restored it. Those samples supply timing data only. A separate SIGTERM test restored both active display configurations. Rejected selections left the active state intact. The ordinary mirrored desktop reproduced all twelve plane, pixel and CRC stages, and the nested desktop matched four reference images including the window screenshot and overview.

A separate cost run used four fresh processes in DMA-BUF/readback/readback/DMA-BUF order. Each process rendered 120 frames per output with just the KMS trace and a 100 ms process sampler active. The table gives the median of two process runs per route. CPU sums user and kernel execution for the whole process, including startup and restoration, divided by 240 confirmed presentations. PSS is the highest sampled proportional resident memory. Peak RSS comes from wait4.

| Virtual scanout transfer | Process CPU ms per presentation | Sampled peak PSS MiB | Peak RSS MiB |
| --- | ---: | ---: | ---: |
| dmabuf | 114.21 | 126.3 | 128.7 |
| readback | 27.37 | 118.4 | 120.7 |

The software DMA-BUF path exercised GLES copies and kernel framebuffer ownership. The readback path exercised the explicit software fallback. QEMU TCG and llvmpipe account for the cost of both runs. Hardware DMA-BUF bandwidth, CPU cost and power require a physical system. The test covers native presentation workers. Independently positioned outputs in one interactive Wayland session still require desktop integration.

### Window placement and input across logical outputs

A client bound two wl_output globals and requested fullscreen on each in turn. Both monitors had an 800 × 600 raster. The monitor at (−640, −120) had a scale of 1.25, so its fullscreen configure was 640 × 480 and its maximized configure was 640 × 448. Maximizing there, going fullscreen on the 100% monitor, and leaving fullscreen returned the client to its earlier maximized position. The client received pointer enter and touch down at (20, 20) and touch motion at (40, 50). Its popup near the lower-right edge stayed inside the 125% monitor.

The single-output cost check launched four fresh nested processes in baseline/revised/revised/baseline order. Each run warmed 32 cycles and measured 480 cycles of maximize, fullscreen, leave fullscreen and restore. Each request waited for the configure, acknowledged it, and committed a freshly sized SHM buffer. The table reports the median of the two per-build runs. CPU covers all compositor threads over the request loop. Peak PSS is the highest sample taken in that loop. Request time includes client buffer creation and two Wayland round trips. It measures neither page-flip latency nor a physical GPU.

| Nested software renderer | Median request ms | 95th percentile ms | Process CPU ms/request | Sampled peak PSS MiB |
| --- | ---: | ---: | ---: | ---: |
| Previous | 0.161 | 0.678 | 0.453 | 125.4 |
| Output-aware | 0.151 | 0.512 | 0.411 | 106.2 |

The baseline CPU readings ranged from 0.365 to 0.542 ms per request. Two runs per build cannot establish a general speedup. At 125%, nine nested captures matched their references pixel for pixel, including the calendar, keyboard-focused calendar, quick settings, window screenshots and overview. All five captured popover-session inspector trees also matched. The native mirrored Linux VKMS replay verified both controller CRCs and reconstructed pixels at all 12 direct, overlay and composited stages. The independently positioned logical-output test runs in the dispatch harness. Native extended desktop presentation and physical display testing are separate work.

### Per-output client scenes and shared window frame clocks

The dispatch replay mapped an xdg-shell client across two 800 × 600 outputs. The right output used 100% scale and 144 Hz. The left output used 125% scale and 60 Hz with origin (−640, −120). The client occupied 80 × 100 physical pixels on the right and 100 × 125 on the left at the seam. Two independently created GLES contexts imported the retained client attachments after dispatch moved the window. Subsequent captures covered an empty monitor, a window visible only on the left and a popup visible on the right while the parent stayed on the left. All 3,360,000 RGBA pixels across seven readbacks matched the analytical rectangles and clear color.

All 31 wl_surface.frame callbacks arrived once and in order. A late completion from a second monitor left the next commit pending. When a newer queued boundary arrived before an older one, a refresh change from 1 to 60 Hz rearmed its timer and released both requests together. Over 24 callback-only commits, alternating the order of 60 and 144 Hz completions produced a median client timestamp interval of 7 ms with a range of 7–10 ms. Removing the second output discarded its in-flight completion. A snapshot from the remaining output delivered the pending request. These timing samples exercise calloop timers and injected worker completions.

A separate single-output control ran the ordinary nested shell at 1280 × 720 on llvmpipe. A client requested 72 child frame callbacks per round on a 145-surface tree. Each build ran eight fresh processes in two opposite alternating orders. Each process warmed eight rounds and recorded three batches of 24 rounds. The entries are medians across processes of their batch medians. CPU covers threads in the compositor process, including the renderer. Memory is proportional resident memory measured at each batch endpoint.

| Nested callback control | CPU ms/round | Render thread CPU ms/round | Wall ms/round | Endpoint PSS MiB |
| --- | ---: | ---: | ---: | ---: |
| Previous | 1.031 | 0.248 | 16.572 | 110.38 |
| Output-local scenes and window clocks | 1.005 | 0.243 | 16.578 | 110.36 |

Per-process CPU medians ranged from 0.922 to 1.109 ms before and 0.947 to 1.285 ms after. The overlapping ranges support similar single-output cost in this workload. The normal nested desktop reproduced nine reference images and five inspector trees. One screenshot acquisition hit the workspace capacity limit while Cargo was linking. The full popover sequence passed after temporary build space became available. The final mirrored Linux VKMS session validated two direct, seven overlay and three composited stages on both controllers and restored their original states. Physical mixed-refresh displays and a user-launchable extended session remain separate validation targets.

### Multi-output session locks

A private Wayland locker held two independently presented virtual monitors on one DRM card. Linux VKMS ran 1024 × 768 at 60 Hz and 800 × 600 at 56 Hz. Seven stages covered desktop, acknowledged black lock, one mapped image, both mapped images, removal of just one lock role, removal of both surfaces and unlock. All 14 primary-plane readbacks matched their controller’s kernel CRC. The five locked stages also matched their expected solid colors at every pixel. Both original controller configurations were restored. This acquisition used two normal output initializers through a test startup adapter, with llvmpipe rendering into scanout DMA-BUFs.

Two further protocol replays exercised a pending lock with a resized output, a temporary third output removed before presentation and a disconnected locker replaced over a new private connection. The client received the expected 800 × 600, 640 × 480 and 400 × 300 configure sizes and preferred scales. Late confirmations for a replaced owner, old dimensions or removed output could not satisfy the new barrier.

The nested single-monitor cost control used two series of four fresh processes each. Every run captured 25 locked views, issued three 36-request callback-only batches and two 24-frame sparse damage batches, and sampled three quiet states for 450 ms each. All 25 locked views reproduced the same reference pixels in every run. The quiet and callback-only intervals submitted zero frames. The sparse batches each submitted exactly 24 frames. The median callback interval was 17 ms in both builds.

The table uses the series run after the VM and graphics validation finished. It reports medians of two runs per build. CPU includes all compositor threads. PSS is sampled at batch endpoints. Render time covers every submitted lock frame in the process.

| Nested llvmpipe, 1280 × 720 | CPU ms/callback-only request | CPU ms/sparse update | Sparse PSS MiB | Render ms/submitted lock frame |
| --- | ---: | ---: | ---: | ---: |
| Previous | 0.240 | 2.254 | 157.92 | 1.155 |
| Per-output locking | 0.151 | 1.837 | 158.64 | 1.326 |

Individual revised render-time medians ranged from 0.936 to 1.717 ms. In the first series, overlapping build and graphics work, callback-only CPU rose from 0.234 to 0.314 ms per request. The direction changed between series, so these samples establish frame scheduling and image stability but do not establish a CPU speedup. The evidence archive contains both series and their per-thread measurements.

### Extended desktop from the normal launcher

The shipping shell ran with `--kms /dev/dri/card0 Virtual-2 --extend Virtual-1`. The two active VKMS modes were 1024 × 768 at 60.004 Hz and 800 × 600 at 56.250 Hz. A Wayland SHM client filled the second monitor, requested fullscreen on the first and received its new configure and frame callback. A second client then filled the second monitor while the first retained its own image.

At 125% the client configure sizes were 820 × 615 and 640 × 480. The second monitor’s origin moved from x=1024 to x=820. Returning to 100% restored the original layout. The inspector reported controls on the primary monitor, and each native refresh-status file named its own connector. Across seven stages, the 14 primary-plane images matched their respective kernel CRCs. The fullscreen colors matched at every pixel, including the edges after scaling. Both CRTCs returned to their original state on exit. Duplicate connector selection and an unavailable second connector failed before changing either controller.

Each worker submitted nine frames. The secondary’s shell raster upload count was zero bytes. With both fullscreen clients settled, the compositor consumed 21.2 ms of CPU over 1.201 seconds, used 206.5 MiB PSS and submitted zero page flips on either monitor. Guest-clock median render times were 7.39 s on the larger output and 6.19 s on the smaller one. This QEMU TCG guest ran llvmpipe on emulated CPUs. These frame times characterize the correctness fixture. Physical GPU throughput and latency still require hardware measurements.

The single-output control used the earlier projected-scenes binary and the extended-session build in alternating order, then repeated in reverse order. Each series ran four fresh processes per binary. Each process warmed eight rounds and measured three batches of 24 rounds with 72 child callbacks per round. Values are medians of process medians. The first series overlapped VKMS testing. The second followed it.

| Series and build | Compositor CPU ms/round | Render thread CPU ms/round | Wall ms/round | Endpoint PSS MiB |
| --- | ---: | ---: | ---: | ---: |
| First, reference | 0.915 | 0.215 | 16.572 | 110.39 |
| First, extended | 1.022 | 0.250 | 16.588 | 110.18 |
| Second, reference | 1.230 | 0.308 | 16.651 | 110.35 |
| Second, extended | 0.918 | 0.206 | 16.556 | 110.17 |

The CPU difference changed direction between series. Both builds paced the callback workload at approximately 16.6 ms per round. The nested regression also reproduced ten images, including the saved screenshot, and five inspector trees. The existing mirrored session replay passed both direct, seven overlay and three composited stages on two controllers. Its separate controller receipts and the extended-session measurements are in the evidence bundle.

### Moving native outputs from Strata Settings

The native GLES session drove a 1024 × 768 primary at 60.004 Hz and an 800 × 600 secondary at 56.250 Hz in QEMU with VKMS and llvmpipe. Two fullscreen Wayland clients held different colors. Moving the secondary to (−800, 168) preserved both complete scanout images before the clients submitted new buffers. At 125% scale, the actual XDG outputs advertised sizes of 820 × 615 and 640 × 480, with the secondary at (−640, 135). Their lower edges remained aligned. The GTK editor moved the secondary from above the primary to its left, confirmed the result and rejected a stale editor snapshot. Restarting Strata recovered (−800, 0) from disk.

The offline verifier checked 12,664,320 scanned pixels across ten two-output stages against the kernel CRCs. It also verified 11 client frame receipts, restoration of the original DRM state and agreement between Wayland and the inspector. The secondary uploaded zero shell raster bytes. Both controllers recorded zero flips during a 1.205 s idle sample. The process used 72.53 ms of CPU and 204.58 MiB proportional set size during that interval. The dispatch thread consumed 60.17 ms and the configuration reader consumed 12.36 ms. The preceding guest sample used 21.21 ms across the same two threads. Neither acquisition measures physical GPU power or driver latency.

| Nested 72-callback round | Previous | With native arrangement |
| --- | ---: | ---: |
| Process CPU | 1.243 ms | 1.201 ms |
| Render-thread CPU | 0.291 ms | 0.253 ms |
| Elapsed time | 16.906 ms | 17.179 ms |
| Process proportional set size | 100.09 MiB | 86.40 MiB |

Each column summarizes four interleaved launches of the regular nested compositor, with three batches of 24 callback rounds per launch. PSS includes each process’s share of mapped libraries. The measurements make no attribution of the PSS difference to monitor placement. Ten nested images and five semantic snapshots matched the preceding source byte for byte for images and by structure for snapshots. Verification ran 323 Rust tests, 85 isolated graphics tests, the GTK editor test on VKMS and 47 Python profiling tests. The captured data and executable verifier are in `strata-native-arrangement.tar.zst`.

### Previewing a native resolution or refresh rate

The normal KMS launcher drove two VKMS outputs in QEMU with Mesa llvmpipe. Strata Settings previewed a mode on the secondary while the primary continued at 1024 × 768 and 60.004 Hz. A refresh-only preview changed the secondary from 56.250 to 60.317 Hz at 800 × 600. Both controllers kept their framebuffer identities. Killing the client during a 640 × 480 preview let the compositor's 20-second deadline restore the previous mode. A competing editor could neither replace nor confirm the active preview.

The single-output nested callback control used four interleaved launches per binary, each with three batches of 24 rounds of 72 callbacks. The table reports the median of the process medians.

| Per 72-callback round | Previous arrangement build | With display-mode previews |
| --- | ---: | ---: |
| Compositor CPU | 1.208 ms | 1.132 ms |
| Render-thread CPU | 0.255 ms | 0.257 ms |
| Elapsed time | 16.915 ms | 16.663 ms |
| Endpoint process PSS | 95.45 MiB | 85.45 MiB |

The mode controls are inactive in this nested workload. It provides a regression control for callback pacing. Ten image captures matched the previous build pixel for pixel, and five inspector snapshots matched by structure.

In the guest, two refresh-only trials on an otherwise settled secondary took 172 and 197 ms from the editor probe launch to Wayland acknowledgment. The compositor consumed 17.9 and 22.7 ms of CPU across its threads. The 640 × 480 trial took 651 ms elapsed and 408 ms of compositor CPU, including 276 ms on the render workers. Process PSS rose from 196.2 to 207.9 MiB while preparing the replacement buffers. Two later refresh-only samples overlapped client redraws and consumed 499 and 722 ms of CPU, mostly in llvmpipe. These times include guest scheduling and client discovery through Wayland.

Both extended outputs advertised 34 modes. The GTK tests exercised placement, explicit Revert and Keep, and a restart recovered the confirmed 640 × 480 at 59.940 Hz. A new client frame arrived while another process held the configuration lock. An induced write failure rolled back the active refresh rate and preserved the last saved choice. The verifier checked 3,626,496 pixels across three two-monitor captures against the kernel CRCs. The primary returned to its original pixels after Settings closed.

A second guest launched in mirrored mode and exercised GLES transfer to scanout DMA-BUF. A fullscreen DMA-BUF client and its opaque child occupied four planes across two CRTCs. A refresh-only preview retained all four framebuffer identities and destinations. Resizing to 640 × 480 produced the same full blue image and CRC `e76740c2` on both outputs. Selecting the original mode recovered the distinct startup timings on each CRTC. Both guests restored their original DRM state on compositor exit. Physical monitor switching time, GPU memory residency, VRR and power remain hardware validation items.

The evidence bundle `strata-native-modes.tar.zst` includes the guest and nested inputs, the replay verifier, and results for 323 Rust tests, 85 isolated graphics tests, two native GTK editor tests and 47 Python profiling tests.

### Independent monitor scale and GTK client buffers

Two normal GTK4 clients requested fullscreen on named VKMS outputs. Each painted a 96 × 72 logical-pixel rectangle at (32, 32). The secondary started to the left of the primary with their bottom edges aligned. The native GTK editor staged an override and later removed it. Changing the desktop default between those operations exercised inheritance on already mapped clients.

| Settings state | Primary client | Secondary client | Secondary origin |
| --- | --- | --- | --- |
| Both at 100% | 1024 × 768 at 1× | 800 × 600 at 1× | (−800, 168) |
| Secondary override at 125% | 1024 × 768 at 1× | 640 × 480 at 1.25× | (−640, 288) |
| Desktop default at 150% | 683 × 512 at 1.5× | 640 × 480 at 1.25× | (−640, 32) |
| Secondary follows default | 683 × 512 at 1.5× | 534 × 400 at 1.5× | (−534, 112) |
| Secondary at 160/120 | 683 × 512 at 1.5× | 600 × 450 at 1⅓× | (−600, 62) |

GDK reported integer buffer scale 2 for all three fractional factors. A notification of the new logical size and scale can arrive before the replacement GTK buffer reaches the scanout plane. One early 125% capture had 840 edge pixels that differed from the subsequent crisp rectangle. At 1⅓× an early buffer covered only part of the display. The evidence retains those images. The settled capture waits for the test pattern across the framebuffer and verifies it against the kernel CRC. The compositor’s treatment of undersized fullscreen surfaces during that interval remains a separate rendering gap.

| Nested control, per 72-callback round | Native display modes build | With per-monitor scale |
| --- | ---: | ---: |
| Compositor CPU | 1.177 ms | 1.100 ms |
| Render-thread CPU | 0.266 ms | 0.242 ms |
| Elapsed time | 16.808 ms | 16.687 ms |
| Endpoint PSS | 99.48 MiB | 85.87 MiB |

Each column summarizes four interleaved processes with three measured batches of 24 rounds each. The nested workload exercises the existing host-scale path. Its timing and memory samples do not isolate the cost of a native scale override. Ten nested reference images matched pixel for pixel and five inspector trees matched by structure.

The nested calibration observed the GTK client allocate an 800 × 600 ARGB8888 SHM buffer with stride 3200 and set its viewport destination to 600 × 450. Reading that fixture’s GDK mapping gave the actual client texels, including the antialiased edges and the partially painted last row and column. Every source pixel was opaque. All 480,000 RGB texels matched the nested screen capture. A rectangle with an ideal solid background all the way to the physical boundary would be an incorrect reference for this GTK/Cairo buffer.

The resolution and refresh regression also applied a 160/120 override to the secondary after restarting in its saved 640 × 480 mode. Switching the physical mode to 800 × 600 changed the Wayland logical size from 480 × 360 to 600 × 450. Reverting recovered 480 × 360 and preserved the override. The primary stayed at 1024 × 768 throughout.

The native guest independently captured its GTK client's 800 × 600 BGRA buffer at 160/120. Every RGB pixel matched both the secondary scanout and the nested GTK reference. The secondary kernel CRC was `124fcd7f`. Across five extended and three mirrored stages, the verifier checked 9,212,160 scanout pixels, the output geometry and the unchanged physical mode timings. In the mirrored session, both controllers displayed the same framebuffer image at each scale. At idle with two GTK clients mapped, both controllers recorded zero page flips over 1.201 s. Strata consumed 22.69 ms of CPU, of which dispatch used 18.58 ms and the configuration reader used 4.11 ms. Process PSS was 213.02 MiB.

The native tests used VKMS, QEMU TCG and llvmpipe. They do not measure physical GPU bandwidth, latency or power. The bundle `strata-per-monitor-scale.tar.zst` contains the native and nested source pixels, kernel CRCs, timed samples, GTK editor and mode regressions, full test logs and the replay verifier.

### Fullscreen clients waiting for a replacement buffer

On the previous compositor, an undersized 160 × 96 translucent fullscreen client appeared at the top left of an 800 × 600 output. The purple application behind it remained visible. All 480,000 pixels differed from the expected centered image over black. The revised nested compositor matched all five full-frame references, including the transition from 100% to 125% with no intervening client commit and the return to the underlying desktop.

Two VKMS extended-output acquisitions exercised the native launcher with a 1024 × 768 primary and an 800 × 600 secondary. The smaller client occupied exactly 200 × 120 physical pixels after the scale change. A 1280 × 896 client retargeted to the primary stayed cropped there. All 24 primary-plane readbacks and corresponding CRTC checksums matched across software readback and GLES transfer to scanout DMA-BUF. Both guests restored their incoming KMS state. The tests used llvmpipe. Physical GPU timing, energy and display behavior still need measurement.

The socket-backed tests exercise input in the black margin, a window above the fullscreen client, committed xdg geometry offsets, attached modal dialogs and restored floating geometry. Another ten nested images and five inspector snapshots matched the preceding compositor, covering window stacking, overview, Quick Settings and the calendar.

The settled callback workload interleaved four launches per build. Each launch measured three batches of 24 rounds with 72 callbacks per round. Median compositor CPU per round was 1.074 ms previously and 1.020 ms after the change. Render-thread CPU was 0.264 and 0.248 ms, elapsed time was 16.587 and 16.562 ms, and proportional set size was 110.447 and 110.481 MiB. These measurements characterize the settled path on this host. The benchmark does not isolate the cost of resizing.

### Output membership for fullscreen surfaces and floating popups

The previous compositor drew an oversized fullscreen buffer only on its assigned monitor but sent the client enter events for both monitors. The client underneath also reported both, because it retained its original buffer while the secondary changed to 125%. The revised compositor passed all nine membership and preferred-buffer-scale checks over the Wayland socket. After retargeting, the foreground client reported only the primary at integer buffer scale 1. The underlying client reported only the secondary at integer buffer scale 2.

The native fixture checked 12 primary-plane images and their matching kernel CRTC checksums over six stages with two VKMS outputs. A separate socket-backed test checked the exact fractional scales of 120/120 and 150/120, duplicate enter and leave events, and a floating popup crossing the seam through its eight-pixel geometry inset. Ten nested application and shell captures and five inspector snapshots matched the preceding compositor. These checks use llvmpipe and virtual outputs.

Across four interleaved nested launches per build, the 72-callback workload measured median compositor CPU of 1.154 ms per round on the preceding build and 0.879 ms on the revised build. Render-thread CPU measured 0.264 and 0.190 ms, elapsed time measured 16.598 and 16.656 ms, and proportional set size measured 110.315 and 110.108 MiB. This is a settled single-output regression workload. It does not isolate the multi-output membership calculation.

### Scale delivery for mapped and parked surfaces

A single-monitor refresh previously returned immediately when a second logical monitor disappeared. Existing child surfaces could keep the removed monitor’s scale. A separate full notification pass on a scale edit could also update a parked window’s surface preferences while leaving its per-window cache stale. A real Wayland client now checks a toplevel, synchronized subsurface, popup and unassigned surface through output removal, scale changes and workspace restore. A repeated settled refresh generated zero additional scale events.

On two VKMS outputs, two GTK clients exercised five configurations including 100%, 125%, 150% and 160/120. All 6,332,160 captured pixels passed the GTK pattern and CRTC checksum checks. At 160/120 the full secondary image also matched the client’s submitted SHM bytes. The idle GTK desktop recorded zero flips on both outputs during 1.20 seconds. A separate DMA-BUF presentation run reproduced all 12 fullscreen captures from the previous compositor and all nine preferred-scale and output-membership reports. Ten nested screenshots and five inspector snapshots also matched. The guests used llvmpipe. The connector-removal test unmapped a logical output in the dispatch harness.

The isolated scale-dispatch workload alternated implementations over seven rounds. Values are median microseconds per refresh. The full pass measures preference lookup and notification checks with stable input. GTK reallocation and presentation are measured separately.

| Mapped toplevels | Previous settled | Revised settled | Previous full pass | Revised full pass |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 0.002 | 0.004 | 0.107 | 0.373 |
| 1 | 0.279 | 0.357 | 0.661 | 0.558 |
| 16 | 4.637 | 1.909 | 11.076 | 5.447 |
| 64 | 19.606 | 6.538 | 47.741 | 21.928 |

Reading the monitor geometry once and walking stored window positions saved 13.068 µs per settled refresh at 64 windows. Maintaining the output list cost 0.078 µs on the one-window settled path. The empty settled path skips building the list. On a scale edit the compositor also updates parked windows and resolves remaining surfaces, including clients that have not assigned a role.

The nested callback control ran two interleaved series in reverse launch order, with eight launches per build overall. Median compositor CPU per 72-callback round measured 0.974 ms previously and 1.024 ms on the revised build. Render-thread CPU measured 0.235 and 0.256 ms, elapsed time 16.641 and 16.560 ms, and proportional set size 110.679 and 110.435 MiB. This single-output control does not exercise the many-window monitor selection loop.

### Display previews during connector changes

The earlier extended session accepted a preview of a disconnected monitor's current mode. It also saved 60.317 Hz after the cable was removed while Keep waited for the configuration lock. A fresh DRM probe detected both disconnects even though the cached connector status still read connected. The revised extended and mirrored sessions kept their previous settings, restored each controller's original timing and accepted a new edit after reconnecting.

The table gives median round-trip times for seven no-change preview/revert pairs after one warm-up. CPU is the sum of scheduler runtime across the compositor's threads for all seven pairs. PSS covers the compositor process. The measurements use a Unix datagram client on VKMS in QEMU TCG with llvmpipe.

| Session | Preview ms | Revert ms | Shell CPU ms | PSS MiB, before → after |
| --- | ---: | ---: | ---: | ---: |
| Prior extended session | 3.71 | 2.08 | 113.0 | 185.6 → 185.6 |
| Extended with probes on every revert | 7.58 | 11.73 | 236.1 | 185.6 → 185.6 |
| Extended | 8.73 | 2.62 | 182.5 | 185.7 → 185.7 |
| Two-controller mirror | 3.24 | 1.44 | 25.7 | 146.5 → 146.5 |

The renderer probes connector state for previews, including no-change previews. Releasing an unchanged trial has no DRM state to restore and skips the probe. Keep probes on the settings I/O thread after taking the write lock. These measurements include event dispatch and other compositor threads. Physical monitor detection latency depends on the connector and driver.

During the extended disconnect, the surviving output presented a new 1024 × 768 blue client frame. The framebuffer pixels and kernel CRTC checksum agreed (`d06f0dd4`). The standalone GTK display and placement checks also exercised a resolution change, timed rollback and restart with a saved per-monitor scale. Full output removal and re-enumeration, shared-controller hardware clones and physical displays require separate validation.

### DRM connector events in an open GTK monitor editor

The previous native build kept reporting an available output after a VKMS cable disconnect and saved an arrangement that included it. In the revised extended session, a placement writer acquired the settings lock after the disconnect, detected the change and left the configuration byte-for-byte intact. The surviving output presented a new 1024 × 768 frame. Its RGB pixels produced the same CRC as the virtual controller (`d06f0dd4`).

| Configured outputs | Cable transitions | Median publication latency | Observed range | Probe thread CPU across eight transitions |
| --- | ---: | ---: | ---: | ---: |
| Two extended outputs | 8 | 28.059 ms | 22.062–171.882 ms | 68.184 ms |
| Two-controller mirror | 8 | 7.592 ms | 5.037–12.878 ms | 32.146 ms |

Each transition metric starts at the configfs cable change and ends when a reader observes the new connector list in the atomic status file. The reader samples at one-millisecond intervals. Both guest runs used QEMU TCG and llvmpipe. The probe thread recorded zero scheduled CPU time during idle windows of 1.036 s and 1.002 s, respectively. These whole-guest timings include scheduling delays and do not predict physical monitor detection latency.

In both configurations, unplugging Virtual-1 during the GTK mode confirmation dismissed the dialog, restored the previous resolution and replaced the mode controls with a disconnected row naming the connector. Reconnecting restored the controls in the same window. The extended session left the untouched output's status inode unchanged throughout eight cable events. Both sessions restored their startup DRM state at shutdown.

### Native window recovery after a cable change, 3 December

A fullscreen SHM client supplied an 800 × 600 blue buffer. In the preceding build its only output remained the disconnected secondary. In the revised extended session the client entered the 1024 × 768 primary, left both outputs during blackout, and entered the secondary when it alone reconnected. The surviving primary showed the original blue buffer at (112, 84) with black margins. All 786,432 pixels matched the expected image. The kernel CRTC checksum was `eefa7545`. The restored secondary and both mirror captures matched the solid 800 × 600 image and checksum `16c3ec62`.

| Session | Elapsed from initial sample to unplug sample | Compositor CPU over that interval | RSS at unplug | PSS at unplug |
| --- | ---: | ---: | ---: | ---: |
| Earlier extended build, stranded client | 218 ms | 240 ms | 192.14 MiB | 189.46 MiB |
| Extended, fullscreen transfer | 239 ms | 400 ms | 173.16 MiB | 170.57 MiB |
| Mirrored, one member still connected | 73 ms | 10 ms | 135.50 MiB | 132.98 MiB |

Each row is a single run on two virtual CPUs with QEMU TCG, VKMS and llvmpipe. The extended client reported the changed output 116 ms after the fixture began checking its membership. The reference and mirror cases first waited for the connector status file, then checked the client's existing membership. The CPU samples include all compositor threads, software rendering and concurrently queued work. Reading the client status and process memory also takes time. These figures describe the observed transitions. Measuring physical frame latency and steady-state memory requires a hardware run.

### Parking a disconnected controller, 3 December

A real fullscreen client moved to the primary monitor after its 800 × 600 secondary disconnected. It repainted six times while the test changed the desktop color scheme. The reference uses the preceding release's rendering path with thread identification added to its frame trace. The two builds ran in successive compositor sessions in the same guest. The interval begins after the disconnect readback and ends after the six edits.

| During the six edits | Reference | Revised |
| --- | ---: | ---: |
| Secondary frame evaluations | 13 | 0 |
| Secondary submissions | 6 | 0 |
| Secondary accumulated frame time | 55,702.12 ms | 0 ms |
| Secondary renderer CPU | 2,138.42 ms | 0 ms |
| Primary submissions | 7 | 7 |
| Primary renderer CPU | 3,173.16 ms | 1,147.75 ms |
| Whole-shell CPU | 154,730 ms | 78,120 ms |
| Elapsed observation interval | 81,029.44 ms | 42,558.18 ms |

| Whole-process memory | Before disconnect | Before edits | After edits |
| --- | ---: | ---: | ---: |
| Reference PSS | 189.17 MiB | 191.00 MiB | 255.12 MiB |
| Reference RSS | 191.80 MiB | 193.62 MiB | 257.74 MiB |
| Revised PSS | 169.11 MiB | 168.22 MiB | 207.37 MiB |
| Revised RSS | 171.68 MiB | 170.79 MiB | 209.94 MiB |

Worker CPU comes from Linux schedstat for the TID identified in each output's trace. Frame time includes waits and each software-rendered submission. Process CPU includes all compositor and driver threads. These are individual runs with QEMU TCG, VKMS and Mesa llvmpipe. A separate comparison with the unmodified preceding release observed 14 secondary frame evaluations, six submissions and 2,880,000 damaged pixels. The initial parking implementation recorded zero for all three.

On a single-output replay, four consecutive presented frames exercised client direct scanout, a primary plus overlay plane, the black offline primary, and the restored overlay. The combined client image had kernel CRC `439c574a` before and after the unplug. The blank had CRC `49d11f3b`. The client submitted no new buffer between unplug and restoration. Separate replays checked an authenticated lock surface on a disconnected controller and a mirror with only one connected member. Physical display timing, driver-specific disconnect errors and power draw require hardware measurements.

### Wayland dispatch wakeups across connector changes

The previous release parked each disconnected render worker after presenting black. Each configured output still had a dispatch timer that signaled its eventfd every 100 ms. The candidate shares the session service check and targets connected outputs, outstanding lock work and pending mode changes. Two independent VKMS replays exercised every connection state. For each build and stage the guest recorded three one-second untraced dispatch-thread intervals and a separate 2.5-second strace interval. The table gives the final replay. CPU uses the median untraced thread time per wall second.

| Connector state | Prior signals/s | Revised signals/s | Prior CPU ms/s | Revised CPU ms/s |
| --- | ---: | ---: | ---: | ---: |
| Both connected | 19.6 | 19.2 | 26.36 | 10.41 |
| Primary only | 18.8 | 9.6 | 12.77 | 8.48 |
| Both unplugged | 20.0 | 0.0 | 6.16 | 2.92 |
| Secondary only | 19.6 | 10.0 | 26.46 | 8.59 |
| Both reconnected | 19.6 | 19.2 | 19.01 | 18.93 |

The independent first run also went from 18.7 output signals/s to zero with both cables unplugged. Its CPU medians were 4.99 and 7.55 ms/s. CPU time varies under virtual scheduling. The revised main thread still wakes for the shared session service timer and recorded 9.9 voluntary context switches/s in the final blackout sample. Power consumption on a physical GPU remains unmeasured.

The virtual KMS replay exercises screen blanking, reconnection, shutdown with every output unplugged and rollback of an unconfirmed mode through Wayland. The lock replay checks the contents of the offline framebuffer and the CRC from the virtual controller. A nested run uses the normal recording shortcut and decodes the video after a Quick Settings interaction. The archived raw syscalls, thread counters, mode snapshots, video, pixel checks and replay scripts are in `strata-output-wakeups.tar.zst`.

### Sleeping the dispatch thread with all native outputs unplugged

The per-output timer sweep removed eventfd writes to unplugged outputs. Its shared service timer still returned the Wayland thread from epoll about ten times each second with every cable absent. The candidate disables that timer while the unlocked native session has no connected output and the configuration reader has a registered wake source. The render worker now reports a changed display mode directly. SIGTERM and SIGINT also have their own wake source. Keeping the service timer for a running locker preserves supervision after an authenticated client exits.

| Connector state | Prior polls/s | Revised polls/s | Prior CPU ms/s | Revised CPU ms/s | Prior PSS MiB | Revised PSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Both connected | 20.8 | 20.4 | 15.18 | 27.04 | 180.56 | 161.43 |
| Primary only | 20.4 | 19.1 | 10.94 | 31.37 | 167.94 | 149.30 |
| Both unplugged | 9.2 | 0.0 | 11.71 | 0.00 | 155.31 | 137.19 |
| Secondary only | 20.4 | 20.8 | 9.62 | 22.66 | 182.13 | 164.71 |
| Both reconnected | 20.4 | 19.6 | 38.74 | 19.80 | 210.77 | 194.01 |

The independent SIGTERM run observed 9.2 and 0.0 completed polls/s during the blackout. The table comes from the SIGINT run. Each stage samples three untraced one-second dispatch-thread intervals, traces epoll and eventfd writes separately for 2.5 seconds, then reads process-wide proportional set size. CPU is the median per wall second, and PSS is a single observation per stage. The guest uses VKMS, QEMU TCG and Mesa llvmpipe. These results quantify scheduled work in the virtual test and leave physical power consumption open.

The native replays check connector recovery, both shutdown signals, lock-owner replacement and display-preview expiry. They also apply and reset fractional scaling while the two outputs are parked. Recording and native Settings navigation run separately on nested Wayland. The archive `strata-parked-session.tar.zst` contains raw traces, controller snapshots, framebuffer images, recording and verifiers.

A third replay ran after the other guests finished, with the candidate first to check for launch-order effects. Both builds used the same kernel, renderer and software versions. With both monitors unplugged, completed polls/s again changed from 9.6 to 0.0, and dispatch CPU went from 2.41 to 0.00 ms/s. With both monitors connected this run measured 10.46 and 9.16 ms/s, respectively. Connected-output CPU and whole-process PSS vary between runs. The reproducible change is the loss of periodic dispatch work in the parked session.

### Damage from a live window-title edit

Six GTK4 windows ran on a 1280 × 720 nested Wayland output. With the window switcher open, the selected client changed its title from “Quarterly report 1001” to “Quarterly report 1002” and back. Each glyph already had immutable pixels in a retained image. Giving the renderer that image's identity lets it compare consecutive placements across atlas repacks. The comparison uses one 64-bit ID per image and per atlas placement. It scans changed layers linearly and allocates no scratch buffer for the diff. Identical snapshots take the existing pointer fast path.

| Output scale | Prior damaged pixels | Revised damaged pixels | Prior stage pixels | Revised stage pixels | Prior glyph instances | Revised glyph instances |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 125% | 2,663 | 96 | 2,720 | 96 | 19 | 1 |
| 175% | 4,796 | 176 | 4,906 | 176 | 19 | 1 |

A separate insertion made the centered title wider. Most glyphs moved and the renderer repainted 2,873 stage pixels at 125% and 5,192 at 175% in both builds. Seven captured states per scale matched full composition exactly, including the shorter restored title and the desktop after dismissal. Rejecting the atlas shader also produced identical pixels. The default software raster policy matched its prior build. Compared with the atlas path it differed by one channel level in up to 1,422 icon pixels.

| 125% run order | Median composition µs | Median render µs | Process CPU ms/edit | Process PSS MiB |
| --- | ---: | ---: | ---: | ---: |
| Revised 1 | 967 | 3,197 | 4.90 | 157.4 |
| Prior 1 | 1,001 | 3,044 | 4.90 | 155.7 |
| Prior 2 | 966 | 3,105 | 5.52 | 157.5 |
| Revised 2 | 883 | 2,681 | 4.36 | 155.8 |

Each timing run sampled 29 alternating edits after introducing the long title, with one llvmpipe worker and GLES call tracing disabled. Process CPU includes the dispatch and render threads. PSS and complete frame time varied between launches. The repeatable improvement was the smaller composition region and glyph batch. The experiment used Mesa software rendering with the atlas policy explicitly enabled. Physical-GPU latency and power require separate measurements. The raw GTK client replay, captures, call traces, build hashes and verifier are in `strata-sprite-damage.tar.zst`.

### Shell revisions with unchanged visible pixels

With six GTK4 windows and the keyboard switcher open, renaming an unselected window updated its accessible grid cell and redrew a 1280 × 720 framebuffer. The first change taught the render worker to accept a compatible shell revision after its client, raster, sprite and banner comparisons report zero visible damage. The second gave accessibility updates their own revision so an unselected window title can bypass paint on the dispatch thread. A selected title with extra spaces exercises the render-worker check because typography fits it to the same glyphs.

| Update at 125% | Prior rasters / submissions | Worker change alone | Both changes | Prior stage pixels | Revised stage pixels |
| --- | ---: | ---: | ---: | ---: | ---: |
| Unselected window title | 1 / 1 | 1 / 0 | 0 / 0 | 921,600 | 0 |
| Selected title, identical fitted glyphs | 1 / 1 | 1 / 0 | 1 / 0 | 921,600 | 0 |
| Selected title, one visible digit | 1 / 1 | 1 / 1 | 1 / 1 | 96 | 96 |

Two run pairs sampled sixteen edits of each kind. Each entry below gives the median **process CPU milliseconds per 210 ms observation interval**, including idle work. The untouched-switcher control used 1.24–1.37 ms per interval. Both invisible edit workloads produced zero revised submissions across both repeats. All 32 visible edits reached the output.

| Workload | Prior run 1 / run 2 | Revised run 1 / run 2 |
| --- | ---: | ---: |
| Unselected window title | 35.77 / 36.14 | 1.45 / 1.40 |
| Selected title, identical fitted glyphs | 33.24 / 33.58 | 3.18 / 3.51 |
| Visible digit change | 6.14 / 5.34 | 7.67 / 5.25 |

Median PSS during the unselected-title intervals was 156.7 and 157.7 MiB in the prior launches, and 153.1 and 152.5 MiB in the revised launches. After the first selected-title update it reached 156.2–156.9 MiB in the revised launches. The earlier idle interval had already shown launch-to-launch memory variation.

All eleven screenshots matched their reference at both 125% and 175%. At 125% the switcher used GLES atlas pages and its AT-SPI names and focus matched the inspector through the edits. At 175% it used the normal software-renderer policy. A subsequent GTK client repaint and color restoration each damaged 98,294 pixels and matched a full redraw. A separate recording captured 49 VP9 frames at 15 fps. These nested tests used Mesa llvmpipe. Physical-GPU performance and monitor power have separate validation requirements. The raw traces, images, timing samples, video and comparison commands are in `strata-unchanged-scene.tar.zst`.

### Grouped switcher titles and live previews

A 1280 × 720 nested output showed six applications. One had nine windows, so the switcher could show only a subset of their thumbnails. The dispatch thread now tracks which captions read each changed title. An unselected application with a desktop-file name can retain its row pixels, as can a selected application when the changed member is off-page. The render worker can now combine raster, caption and client damage for an expanded preview with stable inputs. A change in preview membership, geometry, scale or stacking still takes the full-composition path.

| Single input at 125% | Prior stage pixels | Revised stage pixels |
| --- | ---: | ---: |
| Rename a window behind a named application row | 921,600 | 0 |
| Rename an off-page member | 921,600 | 0 |
| Rename a window supplying its application caption | 921,600 | 1,792 |
| Rename a visible preview | 921,600 | 1,246 |
| Repaint the GTK client surface | 264,273 | 264,273 |
| Rename and repaint the GTK window together | 921,600 | 282,277 |

The timing runs sampled twelve 210 ms intervals per workload in each launch. Entries give median process CPU milliseconds per interval, including idle work. The complete trace also records dispatch CPU and proportional memory.

| Workload | Prior runs 1 / 2 / 3 | Revised runs 1 / 2 / 3 |
| --- | ---: | ---: |
| Settled switcher | 1.64 / 1.37 / 2.00 | 1.24 / 2.12 / 1.07 |
| Off-page title | 37.15 / 35.59 / 48.83 | 1.38 / 16.66 / 1.43 |
| Visible member title | 37.44 / 34.91 / 38.34 | 6.21 / 36.35 / 5.36 |
| Application fallback title | 36.19 / 43.03 / 36.90 | 7.16 / 6.89 / 6.28 |

Median PSS in the off-page workload measured 164.82 / 164.89 / 164.75 MiB in the prior launches and 160.71 / 161.74 / 161.23 MiB in the revised launches. These are whole-process samples from separate sessions. The second revised run recorded higher CPU for off-page and visible member edits. The third pair was collected to check that variation. All three revised runs issued zero submissions across 36 off-page edits. All 72 visible member and fallback-title edits produced submissions.

The 13 states at each scale matched full-composition RGB, including a simultaneous client repaint and title edit. At 125% the switcher used the hardware-policy GLES atlas path on llvmpipe. At 175% it used the software-renderer defaults. A separate seven-state replay removed the grouped application's desktop entry to exercise a title shared by the primary row and its first thumbnail. It also matched full redraws. The AT-SPI cell names and focus matched the live inspector throughout the instrumented 125% edit series. The evidence is in `strata-group-labels.tar.zst`. These nested runs leave physical GPU cost and display latency unmeasured.

## Direct scanout with occluded fullscreen subsurfaces, 3 December 2026

Lowering a mapped child behind an opaque fullscreen root previously switched the native output from overlay scanout to GLES. A front-to-back walk of the applied surface tree now stops at that root and prunes unmapped branches. Visible unsupported buffers and multiple mapped surfaces in front still select GLES. The private Wayland regression exercises twenty committed states, including a mapped grandchild under an unmapped parent.

| Lower-child transition on two mirrored 800 × 600 outputs | Repair pixels | Transfer µs | Shell CPU ticks | Shell PSS KiB |
|---|---:|---:|---:|---:|
| Previous automatic plane assignment | 480,000 | 1,140,610 | 446 | 152,031 |
| Revised automatic plane assignment | 0 | 0 | 14 | 152,281 |
| Revised forced GLES | 18,432 | 20,231 | 11 | 151,643 |

The native KMS session drove 60 Hz and 56 Hz virtual controllers from the same framebuffer. The revised path retired both overlays, kept the client primary, and restored both overlays when the client raised the child. Each of the twelve stages passed per-pixel comparison and independent kernel CRC checks on both controllers in all three runs. The client observed its final buffer releases, and shutdown restored the original DRM configuration. Forced GLES already held a composited image when it repaired the affected rectangle. CPU and PSS are individual QEMU guest samples. Transfer time measures the software frame copy and excludes the atomic flip. Physical GPU latency and power remain unmeasured.

The evidence archive is named `strata-opaque-tree.tar.zst`. Its `verify.py` rechecks the original plane captures, events, CRCs and repair counters. A baseline guest watchdog interrupted the first attempt. The table uses a complete repeat with the same binary and virtual machine configuration.

## Fullscreen fallback snapshot lifetime, 3 December 2026

The render worker now releases the dispatch snapshot and its previous composited desktop after KMS accepts a fullscreen client. Active plane buffers remain pinned through the replacing flip. When the kernel rejects an overlay, GLES renders from the same dispatch snapshot and keeps the resulting desktop for animation.

The Wayland replay mapped 128 one-pixel SHM children behind an opaque DMA-BUF root, then added a visible child. Gperftools took each live-heap checkpoint after both kernel CRCs had matched the expected image, with the client paused before its next commit. The figures count bytes whose allocation stack passed through `SurfaceTreeSnapshot::capture`. Retained GPU storage, client buffer sizes and allocator arenas have separate ownership.

| Committed state | Previous capture bytes | Revised capture bytes |
|---|---:|---:|
| Opaque child on overlay planes | 113,568 | 48 |
| Scaled child falls back to GLES | 48 | 48 |
| Child lowered behind the primary | 57,248 | 48 |

Both automatic-plane sessions and a forced-GLES control passed twelve stages on mirrored 800 × 600 VKMS controllers at 60 and 56 Hz. Each run checked 11,520,000 displayed pixels, independent kernel CRCs, buffer releases and restoration of the original display state. The GLES fallback imported the captured trees before the checkpoint. The source profiler's `--through TEXT` filter reproduces the capture totals and counts recursive matches once. The guest used llvmpipe. These measurements establish CPU-side ownership and pixel correctness. Physical GPU memory and power remain unmeasured.

The evidence archive is named `strata-scanout-retention.tar.zst`.

## Cropped KMS overlay planes at fractional scales, 3 December 2026

A mapped opaque child that crosses the output edge can stay on a hardware overlay when each destination pixel samples one source pixel. Dispatch intersects the child with the physical mode and passes the resulting source origin, extent and visible destination to the atomic request on each controller. The full client buffer keeps its original format, pitch and layout. Moving a wholly offscreen eligible child leaves only the primary. A partly visible scaled child uses GLES, and a kernel plane rejection still composes the original snapshot.

The native test client supplied a two-dimensional color pattern. With the child crossing the upper-left corner at 125%, the two mirrored controllers sampled 105 × 50 pixels starting at buffer pixel (15, 10) and placed them at output pixel (0, 0). At 175% the opposite corner used 28 × 19 pixels starting at (0, 0), placed at (772, 581). Moving the original child partly off the left edge at 150% on one output kept both framebuffer IDs and advanced the overlay source by 18 pixels.

| Mirrored upper-left clip at 125% | KMS route | Repaired pixels | Pixel transfer, µs |
|---|---|---:|---:|
| Previous compositor | GLES readback | 480,000 | 1,304,301 |
| Revised compositor | Overlay | 0 | 0 |
| Revised forced GLES | GLES readback | 12,450 | 37,980 |

The forced-GLES session already had a composited image to repair. The transfer timer measures the software copy and excludes the atomic flip. Each run checked twelve stages against independent image references and kernel CRCs, verified release of the client buffers and restored the original DRM state. Six runs covered the previous compositor, the two mirrored crops, forced composition, a single-output crop and a controller with no overlay plane. The replays compared 57,600,000 displayed pixels in total. Memcpy cost on llvmpipe and VKMS does not establish physical GPU latency, bandwidth or power.

The evidence archive is named `strata-plane-crop.tar.zst`.

## Fullscreen scanout through an offscreen subsurface parent, 3 December 2026

A fullscreen DMA-BUF client placed a mapped one-pixel SHM parent at logical (−101, −57). Its synchronized DMA-BUF child extended back onto the display. The native worker could present the descendant on an overlay above the fullscreen primary. Moving the whole branch behind the root and destroying the visible descendant both restored primary-only presentation. Source cropping on the visible grandchild used the accumulated logical position of the entire branch.

| State at 150% | Previous KMS route | Previous repair pixels | Revised KMS route | Revised repair pixels |
|---|---|---:|---|---:|
| Offscreen SHM parent only | readback | 480,000 | direct | 0 |
| Mapped DMA-BUF grandchild | readback | 480,000 | overlay | 0 |
| Kernel rejects scaled grandchild | readback | 480,000 | readback | 480,000 |
| Grandchild crosses upper-left corner | readback | 480,000 | overlay | 0 |
| Grandchild destroyed | readback | 17,928 | direct | 0 |

On two mirrored 800 × 600 VKMS controllers, the previous shell repaired 2,993,409 pixels across 11 distinct flips sampled by the twelve-stage workload. The revised shell repaired 480,000 pixels. Its single composited stage rebuilt the full framebuffer after VKMS rejected the scaled overlay. The callback-only commit reused the preceding flip on both outputs.

Four runs covered the old and revised shells at 150%, a forced-GLES control at the same scale, and the revised lower-right crop at 175%. Both controllers' kernel CRCs and displayed pixels matched the independent per-stage references, 46,080,000 output pixels in all. Every run checked release of the tracked DMA-BUF attachments and restoration of the initial KMS state. The guest used llvmpipe. Physical GPU latency, memory bandwidth and power remain unmeasured.

The evidence archive is named `strata-offscreen-branches.tar.zst`.

## Suppressing service redraws on a settled lock screen, 3 December 2026

Previously the shared 100 ms service timer requested a host redraw on every connected output, including a settled lock screen that reused its last image. Dispatch now polls the locker, reconciles settings and checks the scheduled display temperature before deciding which lock outputs need attention. It retains the timer’s response interval for locker exit, replacement and scheduled color changes.

Three untraced runs of each shipping executable covered a blank secure output, a mapped lock surface and its removal. Each nested run sampled 2.2 seconds per state. The median across the nine intervals was 10.00 dispatch-thread write calls per second before the change and 0.00 after. Median dispatch CPU time was 2.81 and 2.18 ms/s, respectively. Median process PSS was 155.69 and 155.38 MiB. Individual CPU samples varied across runs. These samples used Weston and llvmpipe.

25 nested lock-screen captures matched the earlier compositor pixel for pixel at 100% and 125%. The traced replay exercised synchronized children, clipping, restacking, removal and three chains of eight callback-only commits. The callback chains submitted zero frames. All twelve changed buffers in each damage batch completed at both scales.

Two virtual KMS controllers used 1024 × 768 at 60 Hz and 800 × 600 at 56 Hz. The guest harness requested the private locker once during compositor startup. Per-thread syscall tracing measured successful output eventfd signals during the following quiet states.

| Quiet lock state | Earlier output signals/s | Revised output signals/s |
|---|---:|---:|
| Both controllers, secure black | 19.19 | 0.00 |
| Both controllers, opaque lock surfaces | 19.20 | 0.00 |
| Secondary disconnected, lock surface retained | 9.60 | 0.00 |

The guest read back the displayed framebuffers and checked their kernel CRCs. An existing blue lock surface turned black at 1700 K and returned to blue when the Night Light schedule ended. Advancing only the guest’s realtime clock crossed both schedule boundaries without locker commits or input events. The second controller retained its lock surface across disconnection, showed black after unlocking offline and recovered its desktop on reconnection. Both runs restored the initial DRM state. Physical GPU and power measurements remain outstanding.

The evidence archive is named `strata-lock-service.tar.zst`.

## Settled window stacks and magnifier settings, 3 December 2026

Sixteen quiet Wayland windows retained their first buffers throughout each sample. A 2.5-second heap trace per build captured allocation traffic on desktop service ticks even though both builds submitted zero frames. CPU and proportional set size (PSS) came from nine separately recorded, untraced 2.5-second intervals per build, in three interleaved sessions per build.

| Measure | Previous | Revised |
|---|---:|---:|
| Bytes allocated during heap trace | 48,668 | 32,478 |
| Allocation calls | 799 | 608 |
| Bytes allocated to rebuild the retained window stack | 6,656 | 0 |
| Bytes allocated reading magnifier preferences | 10,374 | 0 |
| Median dispatch CPU time, ms/s | 5.640 | 4.972 |
| Median CPU time summed across observed threads, ms/s | 6.506 | 8.102 |
| Median process PSS, MiB | 147.22 | 146.90 |

The dispatch thread compares window handles and locations against the retained scene in stacking order. The comparison still takes linear time. An unchanged stack avoids cloning handles and allocating another vector. A restack or move invalidates the snapshot even when the client retains its buffer. Magnifier state follows GSettings change events. A bounded GLib dispatch on the desktop service tick processes preference updates while clients are quiet. Live heap size stayed level in both traced samples. CPU summed across threads present at both checkpoints rose in these short samples. They predate the process-clock measurement below. An overall CPU or power saving remains unproven.

All 26 before-and-after captures matched pixel for pixel. Five covered overlapping floating clients, including moving and raising a window without another client repaint. Seven exercised a magnifier changed by a second process and by shell shortcuts. Fourteen came from two independent virtual KMS controllers at different refresh rates, exercising fullscreen migration, fractional scaling and restoring the desktop. Their kernel CRCs also matched. The guest used llvmpipe. GPU time and power on physical displays remain unmeasured.

The standalone Settings smoke test opened Displays, Appearance and Power through the same D-Bus owner. Its executable links GTK4 and libadwaita, and its window is a Relm4 component. The custom toolkit remains private to the compositor. The evidence includes the ranked allocation stacks, raw checkpoint reconstruction, untraced samples, pixel comparisons and verification scripts in `strata-stack-reuse.tar.zst`.

## Whole-process CPU and the settled panel clock, 3 December 2026

The cadence recorder now reads the compositor’s POSIX process CPU clock at both ends of the measured workload. This includes workers that finish before the second checkpoint. Per-thread scheduler counters provide CPU time and runnable wait for threads observed at both endpoints. A regression test starts and joins a worker entirely within one interval. Its 40 ms of thread CPU appear in the process reading even though its thread is absent from both snapshots.

The earlier 16-window samples have thread snapshots only. In the old build’s median interval, dispatch used 5.640 ms/s and the settings reader used 0.866 ms/s. The revised build’s median interval included dispatch at 4.498 ms/s and rendering at 3.245 ms/s, out of 8.102 ms/s observed. Its highest interval was a separate event, with dispatch at 57.499 ms/s and the settings reader at 30.153 ms/s. Those historical intervals had frame tracing disabled, so the cause of that particular render cannot be established retrospectively.

| Fresh workload on the same revised shell | Intervals | Median process CPU, ms/s | Highest process CPU, ms/s | Submitted frames within the trace |
|---|---:|---:|---:|---:|
| 16 quiet clients, untraced | 9 × 3 s | 4.744 | 5.993 | Unmeasured |
| 16 quiet clients, traced over a minute boundary | 14 × 5 s | 5.073 | 10.855 | 1 |
| Client painting damage, 16 callback rounds per interval | 3 | 130.658 | 231.474 | 48 |

Dispatch accounted for 4.091 ms/s and the settings reader for 0.213 ms/s averaged over the 27 untraced seconds. Median PSS was 146.90 MiB. During active painting the renderer averaged 96.776 ms/s. The 48 submitted frames took a median 1.062 ms and p95 4.961 ms inside the render path on this nested software-rendered seat.

A separate replay kept 16 clients idle and changed only the shell process’s wall clock. Monotonic scheduling continued normally. Holding the clock still and advancing it by 20 seconds within the same minute produced zero evaluations. Crossing the displayed minute and returning to the original time each submitted one frame. Each transition repaired 320 pixels and uploaded 1,280 bytes. The changed glyph fit within a 7 × 10 pixel box. Returning to the original time restored the entire 1280 × 720 image pixel for pixel. The 70-second ordinary-clock run also repaired 320 pixels in its one frame. The scheduler continues to render visible clock changes. The available measurements give no reason to suppress that work.

The evidence archive is `strata-cpu-interval.tar.zst`. It includes the raw samples, attribution of the median and peak intervals, the six clock captures, the independently stepped clock fixture and reports for all three fresh workloads. Physical GPU timing and power remain unmeasured.

## Reacting to shell font preference changes, 3 December 2026

The shell previously parsed its font configuration on the periodic desktop refresh and after a settings-reader reply, including replies that left every font input unchanged. With 16 quiet floating clients, this was the largest single allocation owner in the baseline trace. The compositor now subscribes to the two GNOME interface keys for the font and scale. The font preset and scale from Strata configuration participate in the same change check. The panel clock uses this mechanism with its own four keys. Effective face, weight, style and scale still determine when to clear the shaped text and glyph caches.

| 16 quiet windows | Earlier | Revised |
|---|---:|---:|
| Bytes allocated in a 2.5-second heap trace | 31,662 | 24,864 |
| Allocation calls | 592 | 452 |
| Bytes allocated on stacks passing through font configuration | 6,462 | 0 |
| Render submissions in the trace | 0 | 0 |
| Median process CPU, ms/s | 5.884 | 5.722 |
| p95 process CPU, ms/s | 9.807 | 9.355 |
| Median process PSS, MiB | 147.12 | 147.77 |

Both heap intervals had zero net change in live allocations. The subscription adds signal handlers at startup and avoids reading GSettings or parsing Pango descriptions on quiet ticks. CPU and PSS came from nine separate untraced 2.5-second intervals per executable in interleaved sessions. CPU varies across intervals and these short software-rendered runs do not establish a power saving.

At 125% scaling, all nine Quick Settings captures matched the preceding compositor pixel for pixel. The replay changed the font and scale from a second process, edited the local configuration under active GNOME overrides, reset each override independently, set an explicit default font and changed it again. Three further full-frame comparisons covered a focused Run dialog before, during and after a font change. Its selected text, caret and accessibility focus survived the change. Resetting the font restored the original image on both builds.

The release passed 338 Rust tests, 93 graphical test cases and 56 profiling-tool tests. A separate nested smoke test used the standalone Settings app through its Displays, Appearance and Power entry points. The host used Weston and llvmpipe. GPU timing and power on physical hardware remain unmeasured. Raw checkpoints, ranked stacks, samples, captures and replay scripts are in `strata-font-inputs.tar.zst`.

## Reusing validated settings on idle service ticks, 3 December 2026

The settings worker now compares file bytes with the last validated input held in its cache. An unchanged file reuses the parsed configuration while GNOME appearance and notification reconciliation still runs. The worker and dispatch thread share immutable configuration snapshots. The dispatch thread keeps a separate baseline when an in-flight request begins after a local edit. It still retries a superseded result.

| 16 quiet mapped windows | Earlier | Revised |
|---|---:|---:|
| Median allocated bytes per 2.5-second trace | 25,176 | 14,091 |
| Median allocation calls | 459 | 285 |
| Bytes per trace on stacks through configuration parsing | 7,842 | 0 |
| Bytes per trace on stacks through configuration cloning | 3,018 | 0 |
| Median process CPU, ms/s | 6.568 | 4.733 |
| p95 process CPU, ms/s | 12.646 | 5.429 |
| Median process PSS, MiB | 147.14 | 146.80 |

The first revised trace coincided with a desktop application catalog scan. The shell allocated 277,462 bytes in that interval, of which 261,710 were charged directly to application discovery and search-index functions. The table retains all six independent traces.

| Heap run | Total allocated bytes | Catalog owner bytes | Frames submitted | Net live bytes |
|---|---:|---:|---:|---:|
| Earlier 1 | 25,104 | 0 | 0 | 0 |
| Earlier 2 | 25,176 | 0 | 0 | 0 |
| Earlier 3 | 25,176 | 0 | 0 | 0 |
| Revised 1 | 277,462 | 261,710 | 0 | 0 |
| Revised 2 | 14,067 | 0 | 0 | 0 |
| Revised 3 | 14,091 | 0 | 0 | 0 |

CPU and PSS came from nine untraced 2.5-second intervals per executable. The worker retains the last cacheable snapshot and up to two 256 KiB raw byte buffers. A larger allocation is dropped after reading and the document still undergoes the usual parsing and validation. An ordinary periodic read still opens and reads the file, preserving support for symlinks and missing filesystem notifications.

Twelve full-frame Quick Settings comparisons matched across atomic replacement, in-place editing with preserved size and mtime, invalid JSON, invalid display values, deletion, recovery and bidirectional GNOME settings changes. A burst of twenty replacements ended with the expected configuration and original pixels. A separate nested calendar followed scale changes from an external symlink target, including a padded document larger than 300 KiB.

Two independent virtual controllers ran at 1024 × 768 at 60 Hz and 800 × 600 at 56 Hz. Invalid settings preserved 125% scale. Deleting the settings restored the default scale on both outputs and recreating the file reapplied 125%. All twenty primary framebuffer comparisons and kernel CRCs matched the preceding release. Both runs restored their original DRM state. These tests used llvmpipe. Physical GPU time and power remain unmeasured.

The release passed 339 Rust tests, 93 graphical test cases and 56 profiler tests. The standalone Settings app opened Displays and handled Appearance and Power requests through the same D-Bus owner. The raw samples, before-and-after images, ranked allocation stacks and verification scripts are in `strata-config-inputs.tar.zst`.

## Application catalog reconciliation

An idle shell still walks the XDG application directories every 15 seconds. Each winning desktop ID now retains its source path, a BLAKE3 digest and its parsed entry on the discovery thread. The worker checks the actual file contents and any external `TryExec` guard on each scan. It parses changed files, drops removed entries and sends a sorted snapshot to the shell when the visible catalog changes. A user entry can mask a system entry even when the user file is hidden, unreadable or malformed.

The earlier implementation rebuilt and compared every application record. A timestamp-only cache could miss edits to symlink targets with preserved times. Retaining the complete source texts would have kept 938 KB of input for the test corpus. The digest cache added about 24 KiB of retained Rust heap in this workload. Startup still pays for parsing, plus hashing and constructing the cache.

Six runs per build and locale alternated order on the same CPU. Each process resolved 110 files across four XDG roots, published 21 applications and performed 25 further scans. The complete resolved records matched between builds in all three locales. CPU time came from the scanning thread in an uninstrumented executable. Separate runs counted requested Rust allocation bytes, including successful reallocations.

| Locale | Median warm scan CPU before | After | Warm allocated bytes before | After | Additional retained bytes after initial publication |
|---|---:|---:|---:|---:|---:|
| C.UTF-8 | 3.434 ms | 1.935 ms | 238,794 | 86,238 | 24,246 |
| fr_FR.UTF-8 | 3.371 ms | 1.907 ms | 255,062 | 86,242 | 24,259 |
| sr_RS.UTF-8@latin | 3.285 ms | 1.922 ms | 258,446 | 86,248 | 24,280 |

Median initial-scan CPU ranged from 3.49 to 3.93 ms before and 3.87 to 4.01 ms after. Both probes retained the snapshot delivered to the UI and the state needed by the worker. Subsequent unchanged scans had zero net growth in the Rust allocator probe. The public `profile-app-catalog` example supports fresh and warm discovery state against the same XDG roots.

In a separate nested Wayland session, filesystem events on a sentinel entry confirmed two periodic rescans while the overview was settled. Allocations charged directly to application discovery and search-index functions fell from 592,470 to 366,554 bytes across both scans. Process-wide allocation traffic fell from 1,184,411 to 960,159 bytes. Both intervals had four net live bytes and zero frame submissions. These checkpoints included shell services, filesystem traversal and watch registration.

Eight before-and-after pairs of 1280 × 720 search captures matched pixel for pixel. The shell inspector also reported identical result IDs, names and ordering through localized edits, user masking, fallback to the system entry, nested installation and removal, and two permission changes outside the watched directories. The regression suite additionally covers an external symlink target with a same-length edit and restored modification time, locale changes, invalid UTF-8 and a dangling link.

The release passed 340 Rust tests, 93 graphical test cases and 56 profiler tests. The GTK4/libadwaita Settings window handled Displays, Appearance and Power through one D-Bus owner. These runs used nested llvmpipe. Physical GPU timing and energy were outside the workload. The paired heap checkpoints, CPU samples, pixel captures and replay scripts are in `strata-catalog-refresh.tar.zst`.

## Notification previews with long message bodies

An expanded banner displays up to six lines. Its previous layout shaped every paragraph and constructed every wrapped line before truncating the result. Strata now shapes complete paragraphs until it has filled the available lines. If a visual line or another paragraph follows, the last visible line receives the same fitted ellipsis. A single long bidirectional paragraph still needs complete shaping. The accessible description and scrollable Quick Settings history keep the full body.

A sender replaced a critical notification through D-Bus and changed a digit on its first line. The seven- and 512-paragraph bodies had identical visible geometry. Four fresh processes per executable ran in alternating order on three CPUs with one llvmpipe worker. At 125% output scale, each process warmed up with two updates per input size, then made twelve measured replacements. The table reports the median of the four per-process medians. CPU time comes from the Linux scheduler counter for the Wayland dispatch thread between the client request and observation of the submitted frame.

| Input paragraphs | Earlier CPU per edit | Revised CPU per edit | Damage per edit | Upload per edit |
|---|---:|---:|---:|---:|
| 7 | 1.61 ms | 1.43 ms | 192 pixels | 768 bytes |
| 512 | 23.06 ms | 1.41 ms | 192 pixels | 768 bytes |

Separate heap checkpoints surrounded six replacements of the 512-paragraph body. The process requested 94,905,021 bytes before and 2,308,251 bytes after. Stacks through the text wrapping methods accounted for 92,510,688 and 319,152 bytes respectively. Net live heap changes were −135 and +117 bytes. The public profiler workload also submitted one frame per edit, with identical transferred bytes and output damage across input lengths and builds.

Fourteen paired 1280 × 720 banner captures at 125% and 175% scale matched in every RGB channel. Cases included exactly six lines, overflow, 512 paragraphs, mixed-direction text, a single long paragraph, a compact banner and dismissal. All twelve live banner accessibility trees matched, including action bounds and the full 512-paragraph description. Two further full-frame pairs matched at the top and bottom of the expanded history in Quick Settings. A pointer scroll revealed the thirteenth and final line on both builds.

The shell passed 341 Rust tests, 93 graphical cases and 56 profiler tests. The text regression test compares the preview with the full layout across line-ending formats, blank lines, mixed scripts, narrow widths and different visible-line budgets. These runs used nested Wayland on llvmpipe. Physical GPU time and power were outside this workload. The source inputs, CPU samples, heap checkpoints, frames and verifier are in `strata-banner-preview.tar.zst`.

## Desktop draws underneath blurred shell surfaces

Replacing one visible digit in an expanded notification damaged 192 physical pixels and transferred 768 bytes of shell overlay. A GLES call trace showed that the compositor drew the desktop underneath the rounded blur on every edit. Testing the entire repair rectangle against the opaque interior of the cached blur removed one draw for both Gaussian and Dual Kawase. The test costs one format check and a rounded-rectangle interior check per candidate clip. A partial intersection keeps the full draw sequence, avoiding extra scissors or subdivisions on mixed clips.

Four fresh processes per build ran in alternating order on three CPUs. Each received 24 measured notification replacements at 125% scale after two warmups for each body length. The table reports the median of the four process medians. The worker CPU counter came from Linux schedstat. Elapsed frame and composition times came from the normal frame trace. Separate runs collected disjoint timer queries on llvmpipe, GLES calls, and tcmalloc checkpoints.

| Cost per stable edit | Earlier | Revised |
|---|---:|---:|
| Gaussian or Dual Kawase GLES draws | 4 | 3 |
| Rounded effect stage or Liquid Glass GLES draws | 4 | 4 |
| Blur disabled GLES draws | 3 | 3 |
| Render worker CPU | 2.37 ms | 1.99 ms |
| Elapsed render evaluation | 2.40 ms | 2.01 ms |
| Elapsed composition issue time | 0.56 ms | 0.49 ms |
| Software GLES composition timer | 0.49 ms | 0.46 ms |

Across six long-body edits, process-wide allocation traffic fell from 2,307,839 to 1,907,675 bytes. Calls through the desktop draw accounted for 399,888 bytes before and zero after. The net live heap changes were +197 and +5 bytes. These figures describe allocations during this workload.

Sixty paired nested captures at 1280 × 720 and thirty notification accessibility trees matched. The captures covered two output scales, five effect configurations, Quick Settings keyboard focus and a Run dialog overlapping a banner. Three of five Quick Settings focus changes saved one draw. All four Run dialog edits and edits with a second surface under the banner retained their previous draw counts.

Fourteen paired framebuffer readbacks and kernel CRCs matched on two mirrored VKMS controllers at 800 × 600, 56.250 and 60.317 Hz. The shell directly scanned out a fullscreen PRIME buffer, composed the banner over a changing client, and returned to direct scanout at dismissal. Both builds restored the initial display configuration. Physical GPU latency and energy remain unmeasured. The release passed 342 Rust tests, 94 graphical cases and 56 profiler tests. The raw observations and offline verifier are in `strata-banner-present.tar.zst`.

## Output repair costs on extended desktops

The public recorder now summarizes each render worker's own frame and asynchronous GLES streams, and each KMS presentation group's flip stream. It writes the summaries after recording and can regenerate them from saved CSVs. The frame, GLES and KMS summaries group samples by the relationship between visible damage and repaired pixels. A worker can repaint a small region of its retained output while the next scanout slot needs a larger repair. On one 800 × 600 VKMS controller, a 320-pixel compositor repair resulted in a 480,000-pixel scanout slot repair.

Three fresh nested processes per treatment received the same seven- and 512-paragraph D-Bus notification replacements at 125% scale. Each had 24 measured edits following two warmups per body length. The table reports medians of the three per-process medians. Linux restricted each nested session to three CPUs with one llvmpipe worker. Each row includes live frame and GLES timer tracing.

| EGL buffer age treatment | Measured edits | Typical output repair | GLES output timer | Elapsed host submission |
|---|---:|---:|---:|---:|
| Age reported by the host | 72 | 192 pixels | 1.03 ms | 1.52 ms |
| Forced unknown age | 72 | 921,600 pixels | 10.02 ms | 10.73 ms |
| Minimum known age of three | 72 | 192 pixels | 0.77 ms | 1.50 ms |

All 216 edits changed 192 stage pixels and uploaded 768 overlay bytes apiece. Unknown age required a full repair on every edit. At a minimum age of three, the first measured edit in each process still had a full frame in its repair history. The following edits reused the same 192-pixel footprint. All nine displayed 1280 × 720 captures matched. These controls measure the cost of losing damage history. Physical GPU timing and power remain unmeasured.

The public profiler was also exercised on independent VKMS outputs at 60.317 and 56.250 Hz. Each worker started its own frame ID sequence. The per-controller summaries accounted for flips on both outputs. A saved two-controller mirror trace reproduced six composed flips, two direct scanouts and six overlay presentations in one presentation group. The raw observations, replay scripts and verifier are in `strata-output-repair-report.tar.zst`.

## Copying the completed desktop to a native scanout slot

A scanout slot that missed a full desktop change still needs a full repair on its next use. Once the render worker has identified that repair, it can overwrite the slot directly. The previous native stage advertised alpha, so the GLES transfer blended the completed desktop into the previous slot contents. A regression test planted fractional alpha in the stage and alternated green and blue in the destination. The old copy produced RGB (64, 191, 0) over green where the completed desktop contained (64, 0, 0). The native XRGB stage produced the completed RGB on both backgrounds and preserved all pixels outside two disjoint repairs.

A driver trace observed blend state on all 68 transfer draws per texture format. The earlier format enabled blending on every transfer and the revised format disabled it on every transfer. A separate timed run called the production transfer function on llvmpipe with two alternating offscreen targets. Each measurement included binding a target, issuing the transfer and waiting for its fence. Each process ran on one CPU with one llvmpipe worker. Six fresh processes per format and repair size alternated order, warming up for eight copies before measuring sixty. The table gives the median of the six process medians.

| Repair at 1280 × 720 | Earlier process CPU | Revised process CPU | Earlier elapsed | Revised elapsed |
|---|---:|---:|---:|---:|
| Full output | 10.22 ms | 8.40 ms | 10.65 ms | 8.47 ms |
| Two disjoint patches, 8,448 pixels | 140.3 µs | 116.7 µs | 139.8 µs | 116.7 µs |
| One 192-pixel patch | 28.4 µs | 28.0 µs | 28.0 µs | 27.6 µs |

A second six-pair run allowed two CPUs after the virtual display workloads exited. Full-copy process CPU went from 8.21 to 6.95 ms and elapsed time went from 8.25 to 6.97 ms. An earlier two-CPU exploratory run during compilation and VM testing had a different elapsed-time ordering for full copies and recorded no CPU clock. The raw timings from all three acquisitions are included.

The test checked every RGB pixel of both targets against an independent expected image. These figures cover the copy operation on software GLES. Physical GPU timing, memory bandwidth and power remain unmeasured. The raw samples and native display verifier are in `strata-scanout-overwrite.tar.zst`.

Three VKMS sessions exercised fourteen window-restacking states on two mirrored 800 × 600 controllers at 56.250 and 60.317 Hz. All 84 primary framebuffer captures matched their kernel CRCs. The revised GLES transfer and software readback each reproduced the reference pixels, damage, and scanout-slot repair through the last client edit. Both revised sessions changed resolution to 640 × 480, displayed a blue fullscreen client, returned to 800 × 600, and displayed a second color. All eight resize captures matched the requested colors and both controllers' CRCs. A further twelve-stage replay verified direct scanout, hardware overlay assignment and composited fallback using the virtual DRM planes. Each guest restored its original display configuration.

## Recovering an interrupted recording

The notification banner workload replaced the visible preview 24 times in nested Weston at 1280 × 720 with 125% scale, Gaussian notification blur and llvmpipe. A wrapper then exited with status 23. The previous recorder left the raw component, frame and GPU streams on disk and lost its process samples, thread totals and run metadata. The revised recorder preserved 26 process samples, 16 thread records, and all 27 submitted frames and GPU timer results. Both native and heap capture reported the workload's exit code and a clean compositor shutdown. Two completed heap checkpoints from the interrupted heap capture could be read with the normal stack ranking tool.

| Nested test | Process samples | Observed threads | Submitted frames | GPU results |
|---|---:|---:|---:|---|
| Native capture completed | 42 | 16 | 27 | 27 resolved |
| CPU capture completed | 42 | 17 | 27 | 27 resolved |
| Native workload exited 23 | 26 | 16 | 27 | 27 resolved |
| Heap workload exited 23 | 42 | 17 | 27 | 27 resolved |
| Recorder received SIGTERM | 5 | 16 | 1 | 1 resolved |
| Compositor received SIGKILL | 7 | 16 | 1 | 1 unresolved |

A storage microbenchmark wrote 18,000 synthetic process records, equivalent to one hour of capture at five samples per second. Peak Python allocations measured by tracemalloc fell from 8.13 MiB to 140 KiB. Across six timing runs per method, median process CPU cost was 69.6 ms for buffered end-of-run serialization and 85.2 ms for line-buffered streaming. Both wrote byte-identical CSVs. The additional 15.6 ms per 18,000 records buys visibility during capture and recovery of the last complete sample after abrupt termination. The benchmark measures the recorder's CSV handling and excludes compositor rendering, filesystem durability and the cost of reading procfs.

`strata-profile-recovery.tar.zst` contains the baseline and revised recordings, CPU and heap rankings, interrupted trace replay checks and storage measurements. The CPU recording contains 41 samples across startup and the notification workload. Its ranking is a check that the captured profile can be used. The rendering performance figures earlier in this document use their own workloads and repetitions.

## Memory used by offline report generation

A 72,000-row fixture exercised each of the four trace types. Its source records came from a nested notification workload and a mirrored VKMS session. The generator assigned fresh frame IDs, advanced the vblank sequences, varied timings, and included evaluations with no host submission. These figures measure reading, grouping and reporting the CSVs. Each measurement ran in a fresh Python process pinned to one CPU. The table gives medians of five pairs with alternating order.

| Report | Earlier peak RSS | Revised peak RSS | Earlier CPU | Revised CPU |
|---|---:|---:|---:|---:|
| Frame timing | 133.8 MiB | 31.5 MiB | 749 ms | 667 ms |
| GLES queries | 186.5 MiB | 48.7 MiB | 1,036 ms | 636 ms |
| KMS cadence and repairs | 117.9 MiB | 26.4 MiB | 795 ms | 695 ms |
| Shell components | 45.4 MiB | 15.9 MiB | 172 ms | 146 ms |
| Full offline command | 187.1 MiB | 48.9 MiB | 2,442 ms | 2,076 ms |

The full command includes Python startup and publication of all four JSON files. Its median elapsed time fell from 2.49 s to 2.10 s. Under a 100 MiB Linux address-space limit the earlier command exited with a memory error. The revised command finished and wrote all four expected reports.

Streaming lets each CSV record go after its counters and timing values have been collected. Exact percentile samples and the per-worker asynchronous query index still grow with trace length. Across eleven real recordings and the generated fixture, all 31 reports matched the previous implementation byte for byte. They include separate render workers, mirrored controllers, scanout, an interrupted run, and a freshly recorded nested notification workload. Raw measurements, input seeds, replay scripts and checksums are in `strata-report-storage.tar.zst`.

## Software KMS readback cost

On a software-rendered native session the completed GLES stage must be copied into the rotating DRM scanout slot. Each repaired rectangle used to create and check a framebuffer before reading its pixels. The worker now binds the stage once per repair batch. Across 58 transfers of sixteen disjoint rectangles, a driver trace counted 929 framebuffer allocations and completeness checks in the previous build and 59 in the revised build, including one setup allocation in each. Both issued 928 rectangle reads. Pitch padding and intervening pixels can keep their previous contents.

The revised loop loads each RGBA pixel as a four-byte value and writes opaque XRGB8888 in DRM byte order. This handles arbitrary source alpha and unaligned storage with portable Rust. An exploratory comparison also tried a GLES BGRA read on llvmpipe. It took more process CPU for the full-screen transfer than the standard RGBA read with the packed conversion.

The benchmark exercised each production readback loop on a 1280 × 720 stage, using padded memory destinations on the host. Six pairs of fresh processes alternated order on one logical CPU with one llvmpipe worker. Each discarded eight warmup frames and measured fifty repairs, including GL readback, mapping, conversion, destination writes and renderer cleanup. The table gives medians of the six process medians.

| Repair | Earlier process CPU | Revised process CPU | Earlier elapsed | Revised elapsed |
|---|---:|---:|---:|---:|
| Full screen, 921,600 pixels | 1,189.2 µs | 884.8 µs | 1,190.6 µs | 886.3 µs |
| One patch, 192 pixels | 5.0 µs | 4.9 µs | 5.2 µs | 5.1 µs |
| 16 patches, 14,352 pixels | 68.9 µs | 41.4 µs | 69.3 µs | 41.7 µs |

A GLES regression checks both a full repair and disjoint rectangles on an odd-sized stage. The writable slice begins at an unaligned address. It checks every opaque color, both outside guard bytes and every byte of row padding on GLES 2.0 and 3.0.

Two native VKMS sessions exercised the earlier and revised binaries with mirrored 800 × 600 controllers, 125% shell scale and fourteen client restacking states. Every captured framebuffer matched its controller CRC. Both runs resized to 640 × 480, displayed a fullscreen client, returned to 800 × 600 and restored the original DRM state on exit. Host timing measures software readback into ordinary memory. The VKMS replay checks writes to an actual mapped DRM slot. Physical GPU bandwidth and power remain unmeasured. Raw timings, display captures and the verifier are in `strata-software-transfer.tar.zst`.

## Native scanout import recovery

GLES composition and presentation into a kernel scanout slot have separate requirements. A renderer can produce a complete desktop while rejecting a DRM slot as a GLES render target. The reference compositor exited when the second EGL DMA-BUF import was rejected at startup. During a resolution preview the same fault returned an error and preserved the current display.

The revised compositor probes readback and both mappable slots when the accelerated transfer encounters an incompatible target. A new slot allocation tries the accelerated route again. Resource and device errors reported by DRM export propagate to the caller. An explicit DMA-BUF profiling request also propagates the import failure. Per-frame KMS traces record the route that actually presented.

| VKMS case | Observed outcome |
|---|---|
| Startup import rejected at 800 × 600 | Started in readback, then used DMA-BUF at 640 × 480 and after returning to 800 × 600 |
| Import rejected only at 640 × 480 | Presented through DMA-BUF, readback and DMA-BUF across the three modes |
| Both import and readback probe failed at startup | Exited before presenting a frame and reported both failures |
| Both failed during a preview | Previous mode presented another client repaint and a retry completed through DMA-BUF |
| Forced DMA-BUF import rejected | Startup reported the error. A failed preview kept the current mode usable |
| Normal software renderer | Used readback across both resolution changes |
| Independent 1024 × 768 and 800 × 600 outputs | The larger output used DMA-BUF while the smaller output used readback. Both presented successive client edits |

The Linux VKMS guests used llvmpipe. A test-only EGL interposer substituted the renderer name to exercise the hardware-selection branch and rejected one image import at the specified width. Both CRTCs in a mirror supplied independent pixel checks. The extended desktop ran two separate render workers. Across the reference and revised acquisitions the verifier rechecked 46 primary-plane images, their expected solid colors and their DRM CRCs. The guests restored the original display state. The evidence in `strata-scanout-import.tar.zst` includes the interposer source, mode requests, kernel traces, images and a replay verifier. Physical GPU compatibility remains unmeasured.

## Scanout target rejected after successful presentation

On two mirrored 800 × 600 VKMS controllers, the reference shell presented three frames through DMA-BUF. The guest then rejected a previously usable scanout target just as a Wayland client lowered a subsurface. The reference shell exited before submitting that repaint. The revised shell transferred the same 8,000 damaged pixels from its retained GLES stage into the acquired slot and presented them in a single flip on each controller. The full framebuffer held 480,000 pixels. Readback preserved the per-slot repair area and the undamaged desktop.

The healthy reference and recovered session matched pixel for pixel and by kernel CRC across fourteen stacking states at 125% scale, a change to 640 × 480 and the return to 800 × 600. Both resolution changes used DMA-BUF again. A kernel probe observed seven DMA-BUF CPU-write start/end pairs on the recovering worker, one per nonempty readback transfer. A forced DMA-BUF session ended at the rejection with zero CPU write accesses. When the readback also failed, the worker issued both start and end, reported both errors and submitted no frame.

The evidence in `strata-scanout-rebind.tar.zst` includes the previous and revised traces, lossless plane captures and a verifier. These were virtual displays on llvmpipe, with the hardware transfer preference selected by a test-only EGL interposer. Physical driver behavior and transfer latency require real hardware.

## Rejecting confirmation after a failed display rollback

Two VKMS controllers mirrored a fullscreen Wayland client at 800 × 600. After the render worker recovered from a live scanout bind failure using readback, the fixture made a 640 × 480 preview fail at both DMA-BUF import and its readback probe. The client repainted at the previous size. A subsequent preview of the smaller mode succeeded, and the guest temporarily refused the 800 × 600 slot allocation needed to restore the previous mode.

The reference worker accepted a late Keep from the same editor after an explicit Revert failed. It also accepted Keep after the confirmation deadline elapsed and automatic restoration failed. In both cases the settings file recorded 640 × 480. The revised worker rejected both late confirmations and left the saved display mode untouched. A client repaint still reached both controllers at 640 × 480 while the previous size was temporarily unavailable. Once the fault cleared, the worker autonomously restored 800 × 600. A fresh preview could then be kept and persisted normally.

The two builds produced 48 primary-plane captures across four sessions. Each captured color and size matched the client request and its controller's kernel CRC. Each session restored its initial DRM state on exit. The compositor used software GLES in virtual machines with a test-only interposer selecting the hardware transfer preference. The acquisition and verifier are in `strata-preview-restore.tar.zst`.

## Per-thread scheduling during an output preview

The recorder can now replay the scheduler counters for an interaction inside a longer session. The sampling loop reads task identity and scheduler counters through one open task directory. This keeps both reads associated with the same thread when Linux recycles TIDs. The optional timeline streams complete snapshots to disk. A selected window accumulates only consecutive observations from the same lifetime, so startup and missing samples cannot inflate its CPU or runnable-wait totals.

A 24-thread sleeping target was sampled on one pinned host CPU. Seven paired repetitions alternated the previous recorder, the revised default path and the optional timeline. Each discarded five warmups and timed sixty observations, including serialization and writes when enabled. Median observer CPU per snapshot was 843 µs previously, 487 µs with the revised default and 535 µs with the timeline. The timeline added 2621 bytes per snapshot for this target. These costs cover the task reads and thread output in the profiling process. The benchmark excludes compositor and GPU work.

Two VKMS outputs ran independently. A mode preview changed only the secondary from 800 × 600 to 640 × 480. While that preview was settled, the recorder measured the following deltas within a four-second observation window.

| Output | Observed interval | CPU time | Runnable wait | Scheduler slices | Frame evaluations | Confirmed flips |
|---|---:|---:|---:|---:|---:|---:|
| Primary | 3.83 s | 0.00 ms | 0.00 ms | 0 | 0 | 0 |
| Secondary | 3.83 s | 0.00 ms | 0.00 ms | 0 | 0 | 0 |

The pending preview supplied a deadline without causing periodic redraws. A separate recording crossed the restoration flip. Its primary worker remained idle while the secondary presented the restored size. Before and during the preview, the instrumented runs matched the control’s full-plane images and kernel CRCs. During rollback the secondary initially exposed the black modeset buffer at the restored size. A separate acquisition waited for the confirmed desktop flip. Both restored desktop images then matched their original pixels and CRCs. The existing on-demand render scheduler was retained. Hardware GPU timing, VRAM and energy use require physical measurements.

An eight-second nested notification workload also ran in native, per-thread CPU and heap profiling modes at 125% scale with software GLES. The following are disjoint stack-owner ranks for the CPU capture and the final live heap checkpoint. Startup and GLES driver initialization are included. Owner names attribute the nearest project stack frame, so the heap charged to renderer initialization includes allocations made by its driver.

| Rank | CPU owner | Samples | Live heap owner | MiB |
|---|---|---:|---|---:|
| 1 | `anonymous / JIT code` | 11 | `render_thread::Render::new` | 35.47 |
| 2 | `render_thread::Render::new` | 9 | `effects::Blur::new` | 12.89 |
| 3 | `wallpaper::Wallpapers::new` | 4 | `wallpaper::Wallpapers::new` | 9.01 |
| 4 | `effects::Blur::update` | 4 | `effects::Blur::update` | 8.70 |
| 5 | `app_session::Session::start` | 4 | `effects::gaussian::compile` | 7.58 |
| 6 | `presentation::Graphics::submit` | 4 | `scene_motion::Stage::draw` | 7.27 |
| 7 | `typography::Typography as core::default::Default::default` | 3 | `scene_motion::Stage::prepare` | 3.52 |
| 8 | `scene_motion::Stage::draw` | 3 | `output_scale::pool::RasterPool::acquire` | 2.37 |
| 9 | `scene_motion::Stage::prepare` | 3 | `render_thread::Render::compose_desktop` | 1.77 |
| 10 | `main` | 2 | `output_session::init_output` | 0.33 |

The CPU capture contains 69 samples. The complete ranks, original profiles, native traces, comparisons and replay verifier are in `strata-thread-timeline.tar.zst`.

## Wallpaper decode and texture reuse across native mode changes

The bundled GNOME light and dark wallpapers are opaque 1536 × 1536 images. The previous assets decoded to RGB and then expanded to RGBA for upload. Four PNG encodings were decoded by the same Rust library used in the compositor. Six processes per encoding and theme ran in interleaved order on one pinned CPU. The first decode includes allocation and first-touch costs. The warm measurement is the median of the six process medians after two warmup decodes. Files were in memory before the timer started.

| Artwork | First decode, original → revised | Warm decode, original → revised | Encoded bytes, original → revised |
|---|---:|---:|---:|
| Dark | 19.70 → 13.95 ms CPU | 13.44 → 10.26 ms CPU | 1,313,959 → 1,070,938 |
| Light | 23.91 → 15.59 ms CPU | 16.80 → 12.73 ms CPU | 1,947,909 → 1,535,509 |

The selected PNGs encode RGBA with Sub filtering. The upload path receives four channels directly. The decoded RGBA pixels, dimensions, color profile metadata and physical-dimension chunks match the originals. GdkPixbuf uses different interpolation arithmetic when it sees an alpha channel. The tiled, centered, scaled and other viewport-sized bundled canvases therefore construct an opaque three-channel source before placement. All 42 canvas comparisons matched across seven modes, three viewport shapes and both themes. Custom files retain their own channel layout and opacity.

When GLES crops the bundled texture, a resolution change now updates its destination geometry and reuses the existing upload. Viewport-sized canvases still rebuild. A missing custom file is retried at its next resize. The disabled background can reuse its one black texel. There is no process-wide cache of decoded wallpapers.

In a two-output VKMS session, the secondary changed from 800 × 600 to 1280 × 1024 and back, first under the dark theme and then under the light theme. The reference made eight full wallpaper texture uploads. The revised compositor made four, one per output and theme. Avoiding four RGBA uploads removed 36 MiB of client-side texture input across those mode changes. The normal driver may allocate its own storage. All 24 primary-plane captures matched their controller CRCs and the corresponding reference pixels. Both native sessions restored their launch state on exit.

The nested benchmark launched each build five times under each theme at 125% shell scale. The following medians include the other startup work in the first submitted frame.

| Theme | First frame render, original → revised | Launch to observed first submission, original → revised |
|---|---:|---:|
| Dark | 200.0 → 218.9 ms | 561.7 → 571.4 ms |
| Light | 252.0 → 253.1 ms | 582.8 → 617.7 ms |

The nested and VKMS acquisitions used Mesa software GLES. The native replay verifies real scanout-slot contents. Physical GPU upload latency, VRAM and power remain unmeasured. Raw timings, captures, original assets, the lossless encoding recipe and the verifier are in `strata-wallpaper-uploads.tar.zst`.

## Memory used by blur intermediates

Each output used to allocate an RGBA texture as large as its mode when the desktop scene was created. Gaussian blur uses it for the horizontal pass and ordered effects use it when alternating between source and destination textures. A plain Dual Kawase blur already has a downsampled pyramid and can write its result directly into the filtered output. Creating the RGBA intermediate on first use keeps one 3.52 MiB texture out of a fresh 1280 × 720 compositor with blur disabled or plain Dual Kawase selected. A later Gaussian, tint or refraction pass can allocate it on the render thread. The texture stays available across subsequent effect switches and scale-only changes, and a physical size change drops it. This trades an allocation at first use for a smaller initial set of render targets.

The nested Wayland compositor opened Quick Settings on llvmpipe with 125% shell scale. Five fresh launches per build and configuration alternated order. The table shows medians. The storage count covers all full-output unsigned-byte RGBA texture allocations with null input. PSS and whole-process CPU were sampled after the first submitted frame and a 650 ms settling delay. First-frame render time comes from the compositor. These measurements include driver initialization and rasterization.

| Configuration | Full-size allocations, earlier → revised | PSS, earlier → revised | Process CPU, earlier → revised | First frame render, earlier → revised |
|---|---:|---:|---:|---:|
| Blur disabled | 3 → 2 | 102.0 → 98.4 MiB | 270 → 240 ms | 112.3 → 79.9 ms |
| Plain Dual Kawase | 4 → 3 | 112.3 → 108.8 MiB | 260 → 270 ms | 111.3 → 108.7 ms |
| Gaussian | 4 → 4 | 109.1 → 109.1 MiB | 250 → 290 ms | 103.2 → 120.0 ms |

A two-controller VKMS replay kept the primary at 800 × 600 and switched the secondary to 1280 × 1024 and back. It ran the sequence with blur disabled and again after enabling plain Dual Kawase. Across those mode changes and the initial allocations, full-size texture storage requests fell from 25 to 19. Their cumulative RGBA payload fell by 17.32 MiB. This sum counts requests over time. Physical peak VRAM and allocation latency remain unmeasured.

All 24 native scanout captures matched the corresponding reference pixels and the kernel's controller CRC. Both sessions restored the original DRM state. In the nested UI, seven states covered blur off, plain Dual Kawase, a tint stage, Liquid Glass, Gaussian, and returning to previous settings. All 21 image pairs matched across the default driver configuration and explicit GLES 2.0 and 3.0 runs. The raw traces, recoverable display captures, reversible source patch and verifier are in `strata-blur-scratch.tar.zst`.

## First-use Gaussian programs and disk cache collisions

A source trace on GLES 2.0 and 3.0 found six Gaussian programs at first use. The horizontal and vertical filter inputs are compositor-owned 2D textures. The RGBA variant preserves intermediate alpha and the opaque variant sets it to one. Both produce the same output under renderer debug flags. Compiling those two variants lowered the Quick Settings launch from 19 programs to 15. Quick Settings with blur disabled used 13 programs in both builds. General custom shaders retain their external sampler and debug-tint variants.

Two rounded-mask variants had distinct SHA-256 keys that selected the same file, `22d.bin`, on the GLES 3.0 llvmpipe fixture. At least one shader repeatedly linked from source across warm launches. Readers now check an alternate slot derived from another part of the key after a miss. The writer preserves a different shader in its own primary slot. Both choices share the existing 1,024 filenames and the original binary format. The second lookup can cost an extra file open on a miss. An occupied alternate slot can still be replaced under cache pressure.

A launch from the older populated cache restored 14 programs and compiled the missing one. The next launch restored all 15. Corrupting the alternate copy caused one source link and the following launch again read all 15 binaries. Two concurrent cold writers also left all 15 programs available. A GLES failure fixture rejected invalid GLSL in the second and third specializations and counted one deletion for every previously linked test program. On both GLES versions, the RGBA and opaque filters returned the expected alpha with debug flags on and off, while the general shader applied its requested tint.

Seven paired launches per condition opened nested Quick Settings at 1280 × 720 and 125% scale. Each build used its own cache and the launch order alternated. Medians include all program work in the compositor process. PSS and whole-process CPU were sampled 500 ms after the first observed submission. The first render time comes from the compositor's frame trace.

| Cache condition | Source links, earlier → revised | Binary loads, earlier → revised | Total link time, earlier → revised | First render, earlier → revised | Process CPU, earlier → revised | PSS, earlier → revised |
|---|---:|---:|---:|---:|---:|---:|
| GLSL, Mesa disk cache disabled | 19 → 15 | 0 → 0 | 68.04 → 46.19 ms | 1039.1 → 987.9 ms | 1230 → 1180 ms | 135.0 → 131.3 MiB |
| GLSL, Mesa disk cache warm | 19 → 15 | 0 → 0 | 26.47 → 19.23 ms | 119.7 → 90.7 ms | 290 → 260 ms | 118.9 → 116.3 MiB |
| Persistent program binaries | 1 → 0 | 18 → 15 | 24.96 → 9.51 ms | 106.0 → 92.2 ms | 280 → 250 ms | 117.8 → 106.6 MiB |

All ten nested image pairs matched, covering the desktop, overview, Quick Settings, two blur scales and blur disabled. Two dual-output VKMS sessions kept Quick Settings open across secondary-output resolution changes under both themes. The reference linked six Gaussian variants once and the shipping build linked two once. All 24 scanout captures reproduced the same pixels and controller CRCs. A separate desktop-only control pair never requested the filter. Its 24 captures matched as well. All four sessions restored their initial KMS state. An additional acquisition captured the primary’s previous dark frame on its first flip after the light-theme request. The repeated acquisition waited for a reference wallpaper pixel to show the requested theme before comparing both controllers. Physical GPU time, hardware VRAM and external image sampling remain unmeasured in this sweep. Raw observations, source changes and the replay verifier are in `strata-offscreen-programs.tar.zst`.

## First-use programs for shell masks and blur effects

Quick Settings with plain Dual Kawase previously linked six variants of the rounded mask, six pyramid variants and another six for the optional brightness, opacity and corner pass. Only the two 2D texture variants of each active filter are needed. The shell now compiles the optional pass when an ordered Dual Kawase stage first draws. This moves its first two links to the first use of that effect. It keeps the programs ready when changing back to a previous effect or recovering from an output resize. The mask around overview wallpaper is cleared before the renderer draws client windows.

The nested Wayland session opened Quick Settings at 1280 × 720 and 125% scale. Each result is the median of five fresh launches per build. The builds alternated order and used separate warm caches. The source condition disables Strata’s binary cache and keeps Mesa’s disk cache warm. The binary condition restores the compiled GLES programs. First-frame render time comes from the frame trace. Process CPU and proportional set size (PSS) were sampled 500 ms after observing the first submission.

| Quick Settings effect | Cache | Programs, earlier → revised | Link/load time | First frame render | Process CPU | PSS |
|---|---|---:|---:|---:|---:|---:|
| Plain Dual Kawase | Mesa-warm GLSL | 25 → 11 | 24.48 → 17.53 ms | 131.2 → 115.6 ms | 310 → 280 ms | 118.6 → 113.0 MiB |
| Plain Dual Kawase | Persistent binary | 25 → 11 | 18.24 → 5.40 ms | 111.8 → 100.1 ms | 280 → 250 ms | 108.6 → 103.4 MiB |
| Liquid Glass | Mesa-warm GLSL | 31 → 13 | 73.87 → 32.29 ms | 186.9 → 135.6 ms | 390 → 310 ms | 137.0 → 121.9 MiB |
| Liquid Glass | Persistent binary | 31 → 13 | 65.05 → 21.88 ms | 181.5 → 131.7 ms | 350 → 310 ms | 127.4 → 112.1 MiB |

All 22 nested pixel comparisons matched. They cover both GLES 2.0 and 3.0 with Quick Settings, overview, calendar at 175%, and the desktop with blur disabled. Quick Settings cases exercised all twelve ordered shader programs, including image overlays, wave distortion, refraction, color conversion and pixelation. A live session switched between plain blur, Liquid Glass and ordered Kawase. The ordered output program first appeared on selecting ordered Kawase and was reused on the second selection. Opening the ordered effect from the earlier populated disk cache loaded all 13 programs. Truncating the cache entries caused 13 source links and the next launch restored all 13 binaries. The repaired and original frames matched.

Two native VKMS sessions kept Quick Settings open across secondary-output resolution changes and a live switch from plain blur to an ordered Kawase and refraction chain. The old build created twelve rounded mask variants for two contexts and six variants each for the pyramid, ordered output and refraction. The revised build created four rounded mask variants, two pyramid variants and two variants each for ordered output and refraction when the light configuration selected them. Resizing and restoring the secondary did not trigger further links. All 24 scanout captures matched their controller CRCs and the corresponding pixels across builds. Both sessions restored the original DRM state.

These measurements use llvmpipe. Physical GPU timings, VRAM use and energy remain unmeasured. Raw frame traces, shader observations, lossless captures, a reversible source patch and the replay verifier are in `strata-shell-filters.tar.zst`.

## Uploads beneath overlapping notification banners

Replacing a critical notification over the Run dialog used to import the dialog and panel raster afresh. At 125% scale this transferred 3,686,400 bytes below the banner for a text edit that changed 768 bytes in the banner itself. Each output now retains the lower raster in its own GLES texture. An identical immutable snapshot reuses that texture. A compatible change can upload changed rows. Closing the overlap releases the cached raster. Client previews, tile highlights, blur and frame damage retain their existing composition rules.

| Edit beneath a 1280 × 720 nested output | Earlier lower-layer transfer | Revised lower-layer transfer |
|---|---:|---:|
| Replace notification text, Gaussian at 125% | 3,686,400 bytes | 0 bytes |
| Type in the dialog, Gaussian at 125% | 3,686,400 bytes | 1,984 bytes |
| Replace notification text, Liquid Glass at 175% | 3,694,404 bytes | 0 bytes |
| Type in the dialog, Liquid Glass at 175% | 3,694,404 bytes | 2,752 bytes |

The first appearance still uploads the complete lower image. The 175% raster is 1281 × 721 after converting logical dimensions back to device pixels. For a window switcher with six live GTK4 clients and an opaque notification, the revised first upload was 3,694,404 bytes. Replacing its notification required zero lower-layer bytes. Moving window selection transferred 523,008 bytes. A deliberate lower-layer GLES update failure imported the full 1280 × 720 image successfully and the next typed character used a 3,968-byte region.

Five paired fresh launches at 125% alternated build order. Ten notification replacements and ten edits to the lower dialog each waited for a submitted desktop frame. The table reports whole-interval medians. Process CPU includes surviving threads sampled through Linux schedstat, render time sums submitted frame durations, and proportional set size (PSS) comes from smaps_rollup at the end of each interval. The runs used no GLES interposer.

| Ten edits | Process CPU, earlier → revised | Render time | Elapsed | Ending PSS |
|---|---:|---:|---:|---:|
| Notification | 1391.1 → 1353.2 ms | 1021.4 → 1057.1 ms | 1848.4 → 2009.4 ms | 156.0 → 142.0 MiB |
| Dialog | 985.0 → 1175.3 ms | 872.5 → 919.0 ms | 1364.1 → 1538.3 ms | 158.2 → 142.1 MiB |

The tradeoff is retaining the preceding lower-layer pixels for comparison and spending CPU to find changed regions on a new snapshot. The foreground still follows the normal raster paint path. These measurements cover Mesa software rendering. They establish the change in transfer volume and do not measure physical GPU latency or VRAM.

Across Gaussian, Dual Kawase, Liquid Glass and the injected upload failure, all 32 nested Run dialog frame comparisons matched. All five opaque switcher comparisons matched. The native VKMS control exercised a standalone notification across two mirrored controllers. All 16 scanout captures matched the corresponding controller CRC and the reference pixels, and both builds restored the starting DRM state. Focused stacked-banner comparisons used the nested Wayland seat. The traces, lossless captures, source patch and verifier are in `strata-stacked-underlay.tar.zst`.

## Damage to a notification over a blurred dialog

The preceding upload optimization still replayed the full desktop when a banner changed above the Run dialog. Strata now retains the filtered backdrop while the lower scene stays stable. When the lower shell raster changes, the Gaussian path uses its damaged rectangle and the filter radius to determine which backdrop pixels need recomputing. Live client changes, blur configuration changes and switching windows keep the conservative path. Dual Kawase and Liquid Glass reuse the backdrop on banner-only edits and recompute it when the underlying pixels change.

| Nested 1280 × 720 output | Earlier stage pixels | Revised stage pixels | Revised Gaussian draws |
|---|---:|---:|---:|
| Replace banner text at 125% | 921,600 | 192 | 0 |
| Type outside the blur radius at 125% | 921,600 | 496 | 0 |
| Type inside the radius at 175% | 921,600 | 44,238 | 2 |
| Repaint a Wayland client at 175% | 921,600 | 921,600 | 6 |

Five fresh pairs of nested sessions alternated build order. Each interval made ten same-ID notification replacements or typed ten characters into the dialog at 125% scale and waited for a frame per edit. The table gives medians of whole intervals. CPU sums Linux schedstat for threads present at both boundaries. Render time sums submitted frame durations. Elapsed includes waiting for the recorder to observe presentation. Ending proportional set size (PSS) comes from smaps_rollup. Each process ran on the same three eligible CPUs with one llvmpipe worker. These intervals used the frame tracer without GLES call interception.

| Ten edits | Process CPU, earlier → revised | Render time | Elapsed | Ending PSS |
|---|---:|---:|---:|---:|
| Notification | 841.8 → 122.1 ms | 740.2 → 41.0 ms | 1282.9 → 1001.4 ms | 142.1 → 145.5 MiB |
| Dialog | 772.3 → 45.9 ms | 744.6 → 20.6 ms | 1082.0 → 155.4 ms | 144.3 → 147.7 MiB |

All 77 nested image pairs matched the previous build, including GLES 2.0 and 3.0, text edits inside and outside the blur radius, a window context menu, six GTK4 clients in the window switcher, an injected texture-update failure and live blur settings changes. The public notification workload recorded 3,072 stage pixels across twelve overlapping banner edits at 175% for both short and long notification histories. At 125% its actionless banner missed the dialog and each twelve-edit interval still repainted 11,059,200 pixels. This workload identifies a separate cost for nonoverlapping banners.

The mirrored native backend used the shipping binary twice, first with forced full composition and then with ordinary damage. Both controllers produced matching scanout pixels and kernel CRCs through four states, including replacement and dismissal. All 16 captures verified. The replacement repainted 416 of 480,000 stage pixels and each session restored the original DRM state. The graphics measurements use Mesa software rendering and virtual display hardware. Physical GPU timing, VRAM and power require a hardware run. The replay scripts, frame traces, captured pixels and verifier are in `strata-banner-backdrop.tar.zst`.

## Partial redraws while the Run dialog stays open

The actionless banner at 125% scale in the previous sweep exposed a full-stage redraw on every text edit. The compositor already knew the area changed in the shell raster but discarded it whenever the Run dialog was present. The dialog’s dimming layer covers the desktop with constant opacity while open. The revised path reapplies it inside each repair rectangle and continues to reconstruct the entire stage when the dialog opens or closes. The change requires no additional texture or retained snapshot.

The public profiler’s `--banner-actions` workload keeps the same notification ID while adding and removing a button. At 1280 × 720 and 125% scale, the button extends the banner into the Gaussian-blurred dialog. The following figures sum the physical stage pixels across each interval.

| Operation | Submissions | Earlier | Revised |
|---|---:|---:|---:|
| Edit banner before adding action | 12 | 11,059,200 | 2,304 |
| Add action and enter overlap | 1 | 921,600 | 921,600 |
| Edit taller banner | 12 | 2,304 | 2,304 |
| Remove action and leave overlap | 1 | 921,600 | 921,600 |
| Edit banner after removing action | 12 | 11,059,200 | 2,304 |

Five paired nested launches alternated build order. Each shell ran on the same three eligible CPUs with one llvmpipe worker, a fixed clock and no GLES interposer. Each interval waited for ten submitted frames. The process CPU clock includes threads that exited during the interval. Render time sums the ten submitted frame durations. Elapsed time includes observing each submission through the frame CSV. Ending proportional set size (PSS) comes from smaps_rollup. The table gives medians across whole intervals.

| Ten edits at 125% | Process CPU, earlier → revised | Render time | Elapsed | Ending PSS |
|---|---:|---:|---:|---:|
| Notification | 360.1 → 64.9 ms | 330.2 → 31.4 ms | 983.5 → 971.5 ms | 126.1 → 126.1 MiB |
| Dialog | 337.1 → 30.2 ms | 320.3 → 15.0 ms | 638.4 → 154.4 ms | 126.1 → 126.2 MiB |

The busiest thread groups in the preceding build for ten banner replacements are listed below. Linux schedstat covers each thread present at both interval boundaries. A group’s median can come from a different launch than the whole-process median.

| Thread group | Earlier CPU | Revised CPU |
|---|---:|---:|
| llvmpipe-0 | 309.34 ms | 0.87 ms |
| dispatch | 26.98 ms | 31.64 ms |
| strata-render | 21.48 ms | 26.98 ms |
| gdbus | 3.48 ms | 3.79 ms |
| pump_events mon | 0.41 ms | 0.42 ms |
| strata-config | 0.07 ms | 0.10 ms |

A typed character with the dialog open and no banner repainted 496 pixels of the 921,600-pixel output. All 71 nested comparison frames matched the preceding shipping build pixel for pixel. Cases included Gaussian blur on GLES 2 and 3, Liquid Glass, blur disabled, 100%, 125% and 175% scale, a live Wayland SHM client, a changed blur radius, opening and closing the dialog and transitioning in both directions between single and split rasters.

The shipping build also ran twice on two mirrored virtual KMS outputs with the dialog open. One run forced full composition. The other used the normal damage path. Replacing a short banner repainted 416 of 480,000 pixels. Growing the banner created a separate lower-layer texture and shrinking it restored the earlier image. All 24 scanout captures matched their controller CRCs, the two modes matched across six states and both sessions restored the starting DRM state. The measurements use software GLES and virtual displays. Physical GPU timings, VRAM and energy require a hardware run. The traces, source patch, lossless captures and verifier are in `strata-dialog-damage.tar.zst`.

## Fitting titles and actions in the compositor

The notification painter fitted its title and action labels into owned strings on each changed frame. Fitting “Build output” on the warmed reference build made six allocator calls per paint even though the whole label fit. Strata now borrows canonical text for painting and measures a label of at most 32 bytes before allocating its grapheme-boundary list. A longer label retains the progressive measurement limit. Interior whitespace normalization and grapheme-safe ellipsis produce owned text when required. Banner titles and actions, directional labels and switcher captions share this implementation. Callers that store an owned string retain the existing API.

Five pairs of fresh test processes alternated build order on the same CPU. Each trial fitted the same label 4,096 times, and the time column reports the median of five process medians after the first trial. An independent glibc interposer counted successful malloc, calloc and realloc calls and requested bytes on the emitting thread. Those runs supplied allocation data separately from the timing runs. These are warm measurements with the standard font configuration.

| Fitted label | Allocator calls per fit, earlier → revised | Requested bytes | Time per fit |
|---|---:|---:|---:|
| Banner title | 6 → 0 | 308 → 0 B | 623 → 59 ns |
| View log action | 6 → 0 | 304 → 0 B | 453 → 50 ns |
| Leading and trailing spaces | 5 → 0 | 173 → 0 B | 292 → 56 ns |
| Arabic and Japanese | 6 → 0 | 316 → 0 B | 508 → 74 ns |
| Internal tabs and repeated spaces | 7 → 2 | 568 → 80 B | 679 → 144 ns |
| Clipped long window title | 25 → 22 | 1,544 → 1,300 B | 2226 → 2030 ns |

The six-caption application row also measures shaping, drawing or sprite placement and publishing into the retained batch. The table gives the median of five per-process p50 and p95 durations.

| Output and paint path | Row p50, earlier → revised | Row p95 |
|---|---:|---:|
| 125% raster | 13.33 → 11.84 µs | 15.04 → 17.22 µs |
| 125% GLES atlas | 6.15 → 4.35 µs | 6.38 → 4.57 µs |
| 175% raster | 20.12 → 18.49 µs | 37.96 → 31.79 µs |
| 175% GLES atlas | 6.18 → 4.35 µs | 6.41 → 4.54 µs |

The nested desktop runs compared the two shipping binaries with a stationary Run dialog. Each process ran on three eligible CPUs with one llvmpipe worker and performed ten same-ID notification text changes followed by ten keystrokes. Each change waited for one desktop frame. The table reports median totals across five pairs. The CPU clock includes all compositor threads. Dispatch CPU comes from schedstat. Ending PSS comes from smaps_rollup.

| Ten edits | Process CPU, earlier → revised | Dispatch CPU | Sum of render durations | Elapsed | Ending PSS |
|---|---:|---:|---:|---:|---:|
| Notification | 63.7 → 63.1 ms | 34.7 → 25.7 ms | 28.6 → 23.9 ms | 956.8 → 966.2 ms | 126.4 → 126.0 MiB |
| Dialog | 28.2 → 26.9 ms | 12.8 → 11.6 ms | 13.6 → 13.1 ms | 153.8 → 152.8 ms | 126.4 → 126.0 MiB |

In a separate heap recording, six 512-paragraph notification replacements allocated 1,903,447 bytes in the reference process and 1,899,611 bytes in the revised process. They each produced six frames. Under each of the three largest allocation owners, the largest individual stack requested 393,312 bytes in Mesa’s Gallium driver. The multiline body wrapper accounted for 317,160 allocated bytes in the revised interval. Total live heap at the ending checkpoints was 80.75 and 80.75 MiB. Each full-process CPU profile includes startup and the public 38-edit banner action workload at 125% scale. The sampling profiler recorded 117 reference and 119 revised samples. The following rankings use the revised build. JIT and shared-library samples without a resolved function retain their module label. The memory figures identify the stack that originally allocated outstanding bytes.

| Rank | CPU stack owner | Samples | Live heap stack owner | MiB |
|---:|---|---:|---|---:|
| 1 | `anonymous / JIT code` | 36 | `render_thread::Render::new` | 35.46 |
| 2 | `render_thread::Render::new` | 9 | `wallpaper::Wallpapers::new` | 9.01 |
| 3 | `effects::Blur::update` | 9 | `effects::Blur::update` | 8.70 |
| 4 | `presentation::Graphics::submit` | 8 | `scene_motion::Stage::draw` | 7.27 |
| 5 | `output_scale::pool::RasterPool::acquire` | 7 | `effects::Blur::new` | 5.47 |
| 6 | `shell_ui::rounded::paint` | 6 | `scene_motion::Stage::prepare` | 3.52 |
| 7 | `app_session::Session::start` | 6 | `effects::scratch_target` | 3.52 |
| 8 | `shell_ui::raster_texture::RasterTexture::prepare` | 5 | `effects::gaussian::compile` | 2.50 |
| 9 | `main` | 5 | `output_scale::pool::RasterPool::acquire` | 2.37 |
| 10 | `typography::Typography as core::default::Default::default` | 4 | `shell_ui::raster_texture::RasterTexture::prepare` | 1.19 |

All 42 nested comparison frames matched the preceding shipping build, including mixed-script and clipped notification labels, action changes, blur changes, live Wayland client damage and a switcher containing six GTK4 clients. All five switcher inspector snapshots matched. Nested cases covered GLES 2 and 3 at 125% and 175%. Each shipping binary also ran on two mirrored VKMS controllers. All 24 scanout captures agreed with the kernel CRCs and with their counterpart across builds. The guest restored both controllers after each session. Timings use software rendering. Physical GPU timings and device memory require hardware measurements. The benchmark, allocation counter, raw CPU and heap profiles, captures, source patch and verifier are in `strata-fit-labels.tar.zst`.

## Reusing line breaks across notification replacements

A status notification often changes one line while its remaining lines keep the same text and width. Shaping those paragraphs again accounted for 317,376 allocated bytes across six real replacements. The compositor now retains the logical UTF-8 ranges of complete visual lines for up to eight short paragraphs. It computes the ellipsis for the current view. A change of face, weight, style or scale drops the cache. Each entry retains at most 512 bytes of source and six line ranges. Paragraphs with more text or only partially shaped lines use the existing shaping path. This limits retained source to 4 KiB per typography instance, plus metadata. The cache holds no textures.

A pair of heap checkpoints bracketed six same-ID D-Bus replacements after warmup. The recurring case alternated the first visible line of a 512-paragraph body. The other case changed all seven paragraphs each time. Each case submitted six frames in both builds. Wrapping bytes include every allocation with the preview wrapper on its stack, including nested text measurement.

| Six replacements | Wrapping allocations, preceding → revised | Total process allocations | End live heap |
|---|---:|---:|---:|
| Recurring visible lines | 317,376 → 2,148 B | 1,899,739 → 1,582,651 B | 88.28 → 80.75 MiB |
| All visible paragraphs changed | 808,044 → 808,368 B | 3,075,557 → 3,076,753 B | 80.75 → 80.75 MiB |

Five process pairs alternated build order on one CPU. Each measured trial wrapped 128 bodies. Time per body is the median of five per-process medians after discarding the first trial in each process. Separate runs counted allocator calls and requested bytes on the benchmark thread.

| Preview case | Allocator calls per body, preceding → revised | Requested bytes per body | Time per body |
|---|---:|---:|---:|
| Build status, recurring paragraphs | 245.00 → 11.00 | 52,896.00 → 358.00 B | 80.20 → 0.55 µs |
| Mixed scripts, emoji, CRLF and blank lines | 472.00 → 6.00 | 127,200.00 → 337.50 B | 181.64 → 0.33 µs |
| 96 distinct short paragraphs | 430.00 → 436.00 | 114,687.50 → 114,743.75 B | 145.86 → 148.40 µs |
| Oversized paragraphs | 3,843.00 → 3,843.00 | 1,197,510.00 → 1,197,510.00 B | 1,622.66 → 1,645.43 µs |

With six entirely new visible paragraphs the cache makes one owned copy per admitted paragraph. Across the six live edits this cost 324 additional bytes on wrapping stacks. The eight-entry limit was chosen to cover one six-line banner and a small number of changes. Keeping complete shaped glyph buffers or whole bodies would retain more memory.

The following measurements include the Wayland session, independent render worker and llvmpipe. Five paired sessions on three eligible CPUs with one llvmpipe worker each delivered ten replacements over the Run dialog followed by ten dialog keystrokes. Each change waited for submission. Values are median phase totals. PSS measures proportional resident memory at the end of each phase.

| Ten edits | Process CPU, preceding → revised | Dispatch CPU | Summed render durations | Elapsed | Ending PSS |
|---|---:|---:|---:|---:|---:|
| Notification | 71.1 → 68.6 ms | 40.1 → 38.3 ms | 27.6 → 27.0 ms | 966.3 → 964.8 ms | 126.4 → 126.2 MiB |
| Dialog | 27.6 → 27.3 ms | 12.5 → 12.1 ms | 13.8 → 13.6 ms | 153.9 → 154.3 ms | 126.5 → 126.2 MiB |

The CPU ranking comes from the full shell including startup and 38 banner action edits (174 preceding and 134 revised samples). The live heap ranking comes from the final recurring-paragraph checkpoint. Each sampled stack has one owner. Software driver, JIT and shared-library entries retain their available symbol labels.

| Rank | Revised CPU owner | Samples | Revised live heap owner | MiB |
|---:|---|---:|---|---:|
| 1 | `anonymous / JIT code` | 28 | `render_thread::Render::new` | 35.46 |
| 2 | `render_thread::Render::new` | 21 | `wallpaper::Wallpapers::new` | 9.01 |
| 3 | `presentation::Graphics::submit` | 14 | `effects::Blur::update` | 8.70 |
| 4 | `effects::Blur::update` | 9 | `scene_motion::Stage::draw` | 7.27 |
| 5 | `output_scale::pool::RasterPool::acquire` | 8 | `effects::Blur::new` | 5.47 |
| 6 | `shell_ui::raster_texture::RasterTexture::prepare` | 7 | `scene_motion::Stage::prepare` | 3.52 |
| 7 | `wallpaper::Wallpapers::new` | 7 | `effects::scratch_target` | 3.52 |
| 8 | `main` | 4 | `effects::gaussian::compile` | 2.50 |
| 9 | `app_session::Session::start` | 4 | `output_scale::pool::RasterPool::acquire` | 2.37 |
| 10 | `shell_ui::rounded::paint` | 3 | `shell_ui::raster_texture::RasterTexture::prepare` | 1.19 |

All 44 nested before/after comparisons were pixel-identical, including mixed-direction content, live blur radius changes, resizing the visible preview by editing its body and SHM client updates. The hidden-tail edit changed the accessible description with zero submitted frames. Removing the first paragraph exposed the new tail and submitted a frame. Tests covered 125% scaling on GLES 3 and 175% on GLES 2. The two mirrored VKMS outputs produced 24 scanout captures across the builds, matched the kernel CRCs and restored their original display states. The nested renderer used llvmpipe. Physical GPU time and device memory remain unmeasured for this workload. Raw profiles, allocator records, frame timings, pixel captures, source patch and verifier are in `strata-preview-lines.tar.zst`.

## Preparing diagnostic texture shaders on the first tinted frame

The preceding profile attributed 35.46 MiB of live heap to render-worker initialization. A dependency-level breakdown of the two previous recordings found 29,734,301 bytes under EGL context creation and 6,902,370 bytes under GLES shader linking in each. The shell created three built-in diagnostic texture programs at startup, even for a session with renderer tinting disabled. The ordinary RGBA, opaque and external texture programs cover that entire session. Strata now prepares the three diagnostic counterparts on the first frame with debug flags. Both sets stay with the presentation context. A repeated toggle reuses its programs. This moves the cost of preparing three programs onto the first diagnostic frame.

The profiler's `--owner` and `--callee-prefix 'smithay::'` options group each selected stack by its deepest Smithay callee. The table uses independent end-of-workload heap checkpoints after six same-ID notification replacements. The cold pair disabled both the Strata program cache and Mesa's shader disk cache. The warm pair primed the binary cache in a separate process. The default-cache recordings in the evidence used different source and binary routes and are reported separately there.

| Heap route | Live render initialization, preceding → revised | Within EGL context creation | Within Smithay shader functions | Whole-process live bytes |
|---|---:|---:|---:|---:|
| Source, both disk caches disabled | 42.97 → 39.77 MiB | 28.27 → 28.27 MiB | 14.18 → 10.98 MiB | 88.89 → 85.63 MiB |
| Primed program binaries | 35.32 → 32.14 MiB | 28.22 → 28.22 MiB | 6.58 → 3.40 MiB | 80.82 → 77.43 MiB |

Five pairs of fresh nested Wayland sessions per condition opened Quick Settings at 1280 × 720 and 125% output scaling. Process order alternated. These measurements use llvmpipe, two eligible CPUs and one software raster worker. Shader times sum link and binary-load calls. Startup latency runs from process creation until the harness observes the first submitted-frame record. Process CPU and PSS were read after a further 500 ms. The table gives medians.

| Startup route | Program links / binary loads, preceding → revised | Time in program calls | First submitted frame observed | Process CPU | PSS |
|---|---:|---:|---:|---:|---:|
| GLSL, Mesa cache disabled | 11/0 → 8/0 | 37.65 → 35.90 ms | 1160.3 → 1200.9 ms | 1190 → 1220 ms | 129.37 → 128.21 MiB |
| GLSL, Mesa cache warm | 11/0 → 8/0 | 16.58 → 17.24 ms | 262.7 → 315.6 ms | 270 → 330 ms | 114.90 → 113.75 MiB |
| Strata binaries warm | 0/11 → 0/8 | 7.77 → 5.78 ms | 233.2 → 231.6 ms | 250 → 240 ms | 105.41 → 104.73 MiB |

The source-linking first-frame median rose in the five-pair run. A separate 12-pair confirmation pinned both builds to one CPU, shared a primed Mesa cache, disabled the Strata binary cache and alternated launch order. The first observed frame took 289.1 → 293.9 ms. The median paired change was +8.9 ms, with the revised process faster in 5 of 12 pairs. Time in program links was 18.90 → 18.45 ms and whole-process CPU was 270 → 280 ms. The retained-heap reduction and the three fewer program preparations informed the decision to ship. Startup latency varied with launch conditions.

The following revised CPU ranking uses 128 samples over startup and the public 38-edit notification action workload. The live memory ranking uses the revised, warm-program heap checkpoint after six replacements. Each sample or allocation belongs to one owner. The rankings include software-driver work and still-live allocations made during startup.

| Rank | CPU owner | Samples | Live heap owner | MiB |
|---:|---|---:|---|---:|
| 1 | `anonymous / JIT code` | 36 | `render_thread::Render::new` | 32.14 |
| 2 | `presentation::Graphics::submit` | 13 | `wallpaper::Wallpapers::new` | 9.01 |
| 3 | `render_thread::Render::new` | 9 | `effects::Blur::update` | 8.70 |
| 4 | `output_scale::pool::RasterPool::acquire` | 9 | `scene_motion::Stage::draw` | 7.27 |
| 5 | `app_session::Session::start` | 7 | `effects::Blur::new` | 5.47 |
| 6 | `wallpaper::Wallpapers::new` | 7 | `effects::scratch_target` | 3.52 |
| 7 | `effects::Blur::update` | 6 | `scene_motion::Stage::prepare` | 3.52 |
| 8 | `main` | 4 | `effects::gaussian::compile` | 2.50 |
| 9 | `shell_ui::rounded::paint` | 3 | `output_scale::pool::RasterPool::acquire` | 2.37 |
| 10 | `shell_ui::raster_texture::RasterTexture::prepare` | 3 | `shell_ui::raster_texture::RasterTexture::prepare` | 1.19 |

The ten matched nested capture pairs cover GLES 2 and 3, blur enabled and disabled, 100%, 125% and 175% scaling, the calendar, overview and Quick Settings. A legacy populated cache supplied all eight revised programs without a source link. After every slot was truncated, the shell compiled eight programs and then reloaded all eight on the next launch. Those four captures were identical. A separate readback alternated tint on and off with RGBA atlas regions and an opaque texture. A rejected diagnostic opaque shader released its partial program set, allowed an ordinary frame and retried successfully. A rejected diagnostic atlas shader used individual quads and preserved exact pixels on both GLES versions.

Both shipping builds also ran on two mirrored VKMS controllers. Their 24 captures matched the kernel CRCs and the corresponding RGB data across builds. Both runs restored the original controller state. Physical GPU latency and driver memory remain unmeasured. `strata-render-init.tar.zst` includes the raw profiles, traces, screenshots, patch and offline verifier.

## Waking only the affected lock output

While the session was locked, a hidden app committing a new buffer used to signal every connected output. The render worker already suppressed the duplicate frames. The Wayland dispatch thread now checks the same per-output lock damage as the service timer before waking a renderer. This reuses the existing locker tree and its commit state without building a second index of client surfaces. Changes to lock state, output configuration, and returning to the desktop retain their explicit wake paths.

Five alternating pairs of nested Weston runs used the shipping binaries, the F8 lock shortcut and llvmpipe. A hidden client updated its SHM surface and waited for a Wayland roundtrip after each commit. A separate client held a frame callback until unlock. CPU and elapsed time cover 1,024 roundtrips. The dispatch write count also includes four warmups and a 150 ms drain. The shell and clients shared a three-CPU affinity mask. Values below are medians.

| Measure | Previous | Revised |
|---|---:|---:|
| Dispatch writes | 1,028 | 0 |
| Dispatch CPU (ms) | 70.35 | 62.18 |
| Process CPU (ms) | 103.46 | 96.15 |
| Elapsed (ms) | 291.20 | 296.00 |
| End-of-interval PSS (MiB) | 149.10 | 149.25 |

The reproducible saving is the output signal. The timed intervals include client and scheduler variability. Both traced builds submitted zero frames for all 68 hidden commits. The 26 matched 1280×720 lock captures include synchronized child updates, reordering, overlap and scale changes. Callback-only requests left the image idle. Visible child damage was presented.

Heap checkpoints bracketed 64 more hidden commits after warmup. Cumulative allocation fell from 113,529 to 108,921 bytes (72 bytes per commit). Live heap at the ending checkpoint was 89,931,898 and 89,930,152 bytes respectively. Separate SIGUSR2-gated CPU profiles sampled four warmups and 4,096 roundtrips at 500 Hz per thread. They recorded 66 and 103 samples. The short CPU profiles identify the busiest code paths. Elapsed and CPU comparisons use the uninstrumented pairs above.

The following ranks use disjoint stack attribution. The revised CPU run sampled seven owners. Live heap is a point-in-time footprint including shell startup and software GLES allocations. Raw stacks and ranked results for both builds accompany the evidence.

| Rank | Revised CPU owner | Samples | Revised live heap owner | Bytes |
|---:|---|---:|---|---:|
| 1 | main | 67 | render_thread::Render::new | 41,725,223 |
| 2 | libc.so.6 | 19 | wallpaper::Wallpapers::new | 9,443,004 |
| 3 | CompositorHandler::commit | 10 | scene_motion::Stage::draw | 7,632,832 |
| 4 | Smithay SHM pool worker | 3 | effects::Blur::new | 5,751,384 |
| 5 | grabs::resize_grab::handle_commit | 2 | effects::Blur::update | 5,555,727 |
| 6 | state::Smallvil::output_needs_scene_redraw | 1 | render_thread::Render::draw_session_surface | 3,909,009 |
| 7 | state::Smallvil::window_with_root | 1 | effects::scratch_target | 3,688,368 |
| 8 | — | — | scene_motion::Stage::prepare | 3,686,936 |
| 9 | — | — | client_scene::WindowContent::prepare | 3,525,068 |
| 10 | — | — | effects::gaussian::compile | 3,043,156 |

The two-output Linux VKMS replay used the native KMS backend in a QEMU guest. Its two CRTCs ran at 1024×768/60 Hz and 800×600/56 Hz. Both builds had a one-line test hook to launch the locker in the keyboardless guest. Lock surfaces, secure presentation and client requests used the real Wayland protocol. Dispatch-only strace captured writes to the per-output eventfds.

| Client activity | Previous signals | Revised signals | Frame submissions, primary / secondary (both builds) |
|---|---:|---:|---:|
| 12 hidden commits | 12 per output | 0 | 0 / 0 |
| 4 primary locker updates | 4 per output | 4 primary | 4 / 0 |
| 4 secondary locker updates | 4 per output | 4 secondary | 0 / 4 |
| 4 secondary locker updates while disconnected | 4 per output | 4 secondary | 0 / 4 |

The guest checked both restored display configurations. All 28 native PNGs agreed with their kernel CRCs, and 12 pairs of blank, mapped, updated and retired lock images matched across builds. Physical connector wakeups, GPU energy and scanout timing require a hardware run.

The sweep also passed 353 ordinary Rust tests, 101 opt-in graphics checks and 70 profiler tests. The GTK4/libadwaita Settings smoke test exercised its existing Relm4 window across Appearance and Power navigation. The repeatable workload is documented with the lock profiler in tools/profiling/README.md. Raw trials, kernel traces, PNGs, profiles and the report verifier are included in strata-lock-wakes.tar.zst.

## Preparing image overlays for blur pipelines

The image overlay stage accepts PNGs with padded RGB rows or RGBA transparency. The upload worker used to divide each color channel by 255 even for opaque RGB, check the channel count inside the pixel loop, and push the four result bytes individually. It now chooses one row conversion per image, handles only the visible pixels in each row and appends complete RGBA pixels into one allocation. RGB takes its original channels and opaque alpha. Translucent RGBA keeps the existing integer rounding. The presentation-context fallback consumes the same bytes as the shared-context transfer.

We kept the conversion on the upload worker. Premultiplying straight-alpha colors after bilinear sampling would change translucent edges. The CPU conversion preserves the texture’s filtering behavior without an extra GPU pass. This change preserves the texture format and the decoder’s 512-pixel size limit, with one output allocation in both builds.

The optimized Rust harness alternates previous and revised functions on one allowed CPU. Each row below gives median process CPU milliseconds per image over 13 pairs after one warmup pair. Conversion measures 96 calls on an already decoded original-size image. File loading measures 16 calls including format probing, PNG decoding, the normal size limit and conversion. The benchmark checks output equality before the timed loops.

| Input | Conversion before | Conversion after | File load before | File load after |
|---|---:|---:|---:|---:|
| 512×512 RGBA | 1.027 | 0.415 | 4.865 | 4.364 |
| 511×512 RGB with padded rows | 0.978 | 0.187 | 6.199 | 5.457 |
| 1023×769 RGBA, reduced on file load | 4.972 | 3.242 | 12.584 | 12.273 |

The nested shell loaded each image in Quick Settings at 125% scale on both GLES 2.0 and 3.0. A fixture paused the upload worker before it probed the file. Once released, it woke the render worker and the image appeared. Selecting a missing file restored the pending-state appearance. Across both APIs, all 18 previous/revised pairs of full 1280×720 host captures matched.

| GLES | Input | Changed pixels when loaded | Previous / revised upload worker CPU (ms) | Previous / revised asset frame render (ms) |
|---|---|---:|---:|---:|
| 2.0 | RGB-511 | 106,164 | 11.50 / 12.86 | 531.84 / 613.80 |
| 2.0 | RGBA-1023 | 106,109 | 23.85 / 19.32 | 1246.51 / 761.55 |
| 2.0 | RGBA-512 | 106,090 | 22.02 / 8.22 | 606.90 / 487.65 |
| 3.0 | RGB-511 | 106,164 | 8.53 / 14.79 | 557.27 / 305.76 |
| 3.0 | RGBA-1023 | 106,109 | 18.03 / 19.22 | 680.54 / 260.94 |
| 3.0 | RGBA-512 | 106,090 | 11.08 / 24.02 | 1019.58 / 502.26 |

There is one frame observation per configuration on llvmpipe. It includes software rendering, lazy shader and context work, asset synchronization and frame scheduling. The paired conversion trials isolate the CPU change. Physical GPU upload latency, GPU power and KMS presentation were outside this measurement.

The regression test checks all 65,536 channel/alpha combinations, a padded stride, a short final row and unused backing bytes. An EGL fixture also rejected shared-context creation in the revised shell on both APIs. The worker delivered decoded pixels to the presentation context, an asset frame was submitted, and all six pending, loaded and missing-asset captures matched the shared-context path. Separate GLES readbacks confirmed the two upload paths delivered the same texels. The Rust suite passed 354 regular and 101 opt-in checks. The standalone GTK4/libadwaita Settings navigation check passed. The strata-overlay-pixels.tar.zst archive contains source assets, benchmark source, raw trials, frame records, PNGs and an independent verifier.

## Tracking image effects shared by shell surfaces

Each output now looks up active image effects in its retained asset table by borrowed path. A consumer marks the matching entry. A single pass through the table removes entries that no visible consumer requested and polls the remaining transfers. A newly ready image invalidates all pipelines that use it. A failed image remains recorded until its last consumer leaves. The next selection can retry the file. The worker continues checking its weak interest token before uploading, and the render thread can still import returned pixels if a shared context is unavailable.

Previously every evaluation collected a temporary hash set of active paths and constructed an owned string to look up each distinct path, including cache hits. Tracking requests directly adds one flag per retained entry. Looking up the actual stage paths also lets a config edit, folder, banner or popup immediately change the requested assets. Caching only the previous config revision would also need to account for changes in the visible surfaces.

The Rust harness used the previous and revised production image tables with an EGL renderer and completed uploads before measuring. The table below shows allocations on the calling thread per update and median thread CPU nanoseconds per update. The CPU build used portable optimization level 2. It ran 11 alternating pairs of 100,000 evaluations on one assigned CPU after one warmup pair. A separate allocator-instrumented build counted 64 updates per case. The path lengths in the fixture affect the number of allocated bytes.

| Active paths | Previous allocations / bytes | Revised allocations / bytes | Previous CPU ns | Revised CPU ns |
|---|---:|---:|---:|---:|
| None | 0 / 0 | 0 / 0 | 16.3 | 13.0 |
| One ready | 2 / 135 | 0 / 0 | 136.9 | 40.0 |
| Five references to one ready image | 2 / 203 | 0 / 0 | 257.7 | 168.0 |
| Five references to three ready images | 4 / 305 | 0 / 0 | 421.9 | 171.7 |
| 32 distinct ready images | 33 / 2,736 | 0 / 0 | 3,640.4 | 1,062.1 |
| One recorded failure | 2 / 129 | 0 / 0 | 120.5 | 35.6 |

For the nested run, Quick Settings and the panel used one image at 125% scale while a floating Wayland client requested 48 callbacks with unchanged pixels. The cadence profiler accepted the input settings with `--base-config` and recorded the effective settings. Five alternating pairs of shipping builds ran without a heap or CPU sampling library. Values are medians across trials. For render time, each trial first took the median of its frame records.

| 48 callback rounds | Previous | Revised |
|---|---:|---:|
| Render evaluations | 48 | 48 |
| Submitted frames | 0 | 0 |
| Time per render evaluation (µs) | 58.50 | 60.50 |
| Render thread CPU (ms) | 8.18 | 7.36 |
| Whole process CPU (ms) | 26.93 | 26.31 |
| Elapsed (ms) | 800.89 | 800.97 |
| Ending PSS (MiB) | 157.82 | 157.62 |

A separate pair of gperftools heap checkpoints attributed 90,168 and 84,264 allocated bytes to Blur::update across the same 48 rounds, a reduction of 123 bytes per evaluation. Whole-process allocations rose from 357,426 to 491,441 bytes. The revised interval included background application discovery. Ending live heap was 127,527,784 and 127,527,854 bytes. The measured saving applies to transient render allocations. End-to-end callback cadence remained near the 60 Hz host interval.

Separate CPU profiles gated 500 Hz sampling around 1,024 callback rounds per build. The original recorded 59 samples and the revision recorded 57. Most samples were attributed to dispatch. Linux thread CPU counters supplied the timing comparison above. Below are the ten highest disjoint CPU and live heap owners in the revised captures. The archive includes the full rankings for both builds.

| Rank | CPU owner | Samples | Live heap owner | Bytes |
|---:|---|---:|---|---:|
| 1 | main | 33 | render_thread::Render::new | 41,726,635 |
| 2 | wl_surface request | 7 | effects::Blur::update | 38,592,294 |
| 3 | frame_callbacks::FrameCallbacks::presented | 4 | wallpaper::Wallpapers::new | 9,443,004 |
| 4 | shell::Shell::buffer | 2 | scene_motion::Stage::draw | 7,830,112 |
| 5 | client_scene::ClientScene::capture | 2 | effects::Blur::new | 5,751,384 |
| 6 | render_thread::Worker::send | 2 | libgallium-25.0.7-2+deb13u1.so | 4,475,564 |
| 7 | native_display::scale::resolve | 1 | output_scale::pool::RasterPool::acquire | 4,126,720 |
| 8 | config::Config::blur_profile | 1 | scene_motion::Stage::prepare | 3,688,368 |
| 9 | grabs::resize_grab::handle_commit | 1 | effects::scratch_target | 3,688,368 |
| 10 | CompositorHandler::commit | 1 | effects::gaussian::compile | 3,043,156 |

The full-frame nested replay exercised the panel and Quick Settings with a shared image, removal from one or both surfaces, cancellation while a decode was delayed, replacement, a missing file, and retry after removing and reselecting it. Removing the panel consumer changed only the top 40 physical pixels at 125% scale. The first attachment had one decode probe for both surfaces. Selecting it after both consumers left started a second probe. All 44 previous/revised screenshot pairs matched on GLES 2.0 and 3.0, and the 44 comparisons between the shared-context and forced local-upload paths matched across both builds.

The sweep passed 354 regular Rust tests, 102 opt-in graphics checks, 70 profiler tests and the GTK4/libadwaita Settings navigation smoke test. The membership and upload readback tests also ran explicitly on each GLES version. Nested rendering used llvmpipe. Physical GPU latency, KMS timing and energy use remain unmeasured for this change. Raw checkpoints, sampled stacks, frame records, PNGs, inputs and the verifier are in strata-visible-images.tar.zst.

## Releasing blur scratch buffers during session lock

The previous renderer held temporary blur textures while the session was locked. Two eviction policies were profiled. Discarding both the filtered result and the temporary buffers freed 7.04 MiB of live heap, but an unchanged desktop then spent 145.84 ms on its first frame. The shipping policy releases the Gaussian scratch target, its refraction history and the downsampled pyramid. It keeps the finished result, its damage history and the uploaded source. A pending image loses its receiver and can be requested again when the desktop returns. Unplugging an output releases the image sources and the complete blur cache.

Each comparison used five paired nested Wayland runs per build, alternating order on a 1280 × 720 output at 60 Hz. The panel used Gaussian radius 7, a 511 × 512 image and llvmpipe. The first nine rows are medians without heap instrumentation. The reference build was replayed alongside each candidate. PSS comes from Linux process accounting. The last three rows come from separate gperftools checkpoints with the same scene at 100% scale. The heap and PSS measure process memory. Physical GPU memory requires separate instrumentation.

| Measurement | Reference | Evict result and scratch | Reference replay | Keep result (shipping) |
|---|---:|---:|---:|---:|
| Desktop PSS (MiB) | 158.39 | 158.28 | 158.35 | 158.50 |
| Locked PSS (MiB) | 158.52 | 158.39 | 158.47 | 158.56 |
| Resumed PSS (MiB) | 162.10 | 165.43 | 162.07 | 162.12 |
| Paired lock minus desktop PSS (MiB) | 0.10 | 0.08 | 0.04 | 0.04 |
| F8 to lock confirmation (ms) | 100.94 | 100.81 | 101.12 | 102.73 |
| First lock render (ms) | 70.90 | 72.14 | 71.12 | 68.52 |
| Unlock to first client callback (ms) | 25.57 | 147.18 | 25.02 | 27.27 |
| First resumed desktop render (ms) | 23.33 | 145.84 | 23.43 | 24.75 |
| Scene preparation in that render (ms) | 0.18 | 96.65 | 0.20 | 0.21 |
| Desktop live heap (MiB) | 119.05 | 119.05 | — | 119.05 |
| Locked live heap (MiB) | 118.99 | 111.96 | — | 115.47 |
| Resumed live heap (MiB) | 118.99 | 118.99 | — | 115.48 |

The confirmed lock held 3.52 MiB less live heap. The renderer reused the finished panel when the desktop was unchanged. The live-heap difference is larger than the change in locked process PSS. The first desktop render after unlock took 24.75 ms versus 23.43 ms in the paired reference. The callback time also includes dispatch and submission. The following disjoint rankings cover the revised locked checkpoint. The evidence includes the full rankings for all nine checkpoints.

| Rank | Live allocation owner | Bytes |
|---:|---|---:|
| 1 | render_thread::Render::new | 41,725,735 |
| 2 | effects::Blur::update | 38,518,112 |
| 3 | wallpaper::Wallpapers::new | 9,443,004 |
| 4 | scene_motion::Stage::draw | 7,633,384 |
| 5 | effects::Blur::new | 5,751,384 |
| 6 | Mesa Gallium | 4,475,564 |
| 7 | scene_motion::Stage::prepare | 3,686,936 |
| 8 | client_scene::WindowContent::prepare | 3,525,068 |
| 9 | effects::gaussian::compile | 3,043,156 |
| 10 | image_effect::transfer | 1,050,712 |

A delayed-decode replay registered one probe on each build when the overlay was ready before lock. With the first decode paused until the black frame appeared, the previous build used one probe and the revision used two. The resumed overlay matched the ready-image replay pixel for pixel. Switching the pipeline from Gaussian to Dual Kawase while locked restored the same pixels as a fresh Dual Kawase session. The Gaussian, Dual Kawase, settings-change and interactive nested replays matched 40 of 40 full-frame pairs. The interaction replay exercised partial damage, callback-only commits, subsurfaces and live fractional scaling.

The first native workload recorded a panel image decode failure in the minimal guest and exercised the renderer’s image-missing fallback. The nested image tests above used the loaded overlay. The native DRM workload used VKMS with two virtual outputs at 60 and 56 Hz, llvmpipe and a test-only startup hook to launch the private locker in a keyboardless guest. All 12 secure states matched across the three builds. Hidden desktop commits produced zero submissions or output-worker writes. Four repaints submitted four frames on the corresponding controller, including while the secondary connector was unplugged. All three builds restored the pre-session DRM state.

The reconnect capture waited for the secondary output. At that instant the primary still showed its prior secure frame on the reference and revised builds. A separate replay waited for both display workers to submit their resumed desktops and checked for textured pixels on each controller. 6 of the six full-frame pairs in this replay matched exactly across the reference and revised builds. All 60 readbacks across both native workloads matched the corresponding CRTC CRC. The evidence records the two output timelines separately.

Validation passed 354 regular Rust tests, 103 opt-in graphics checks, 70 profiler tests and GTK4/libadwaita Settings navigation. Three overlay tests also passed on each of GLES 2.0 and GLES 3.0. Physical GPU memory, energy and scanout latency remain unmeasured. Raw measurements, frame records, PNGs, trace fixtures and an independent verifier are in strata-lock-filters.tar.zst.

## Ranking large checkpoints and sampling established render workers

The heap ranker previously loaded both checkpoint byte strings for an interval, split them into lines and decoded the same return address separately for every occurrence. It now reads stack records sequentially and shares the decoded addresses. It resolves each address's nearest Strata symbol once before grouping the samples. Cumulative subtraction still uses the complete stack, including repeated addresses and their order. Ranking retains the stack records needed for symbolization, so its memory cost still grows with the number and depth of stacks.

Five paired trials ranked the 73.8 MiB locked checkpoint from the Gaussian panel replay and used the preceding 68.3 MiB desktop checkpoint for interval subtraction. Each command ran in a fresh process pinned to one CPU. Reference and revised order alternated. The compressed trials read the same two checkpoints through zstd. RSS is the wait4 maximum in MiB. CPU is user plus system time in seconds, including completed child commands.

| Report | Reference RSS | Reference CPU | Revised RSS | Revised CPU | Revised .zst RSS | Revised .zst CPU |
|---|---:|---:|---:|---:|---:|---:|
| Live heap | 228.13 | 2.93 | 35.13 | 1.52 | 35.14 | 1.64 |
| Cumulative allocation | 375.77 | 5.41 | 85.87 | 2.93 | 85.87 | 2.92 |
| Interval allocation | 443.87 | 4.77 | 79.57 | 2.05 | 79.57 | 2.22 |

All 45 complete rankings matched the original tables byte for byte. The same held for owner paths, callee groups, frame filtering and an empty selection. The revised commands completed all three reports with a 144 MiB address-space limit using raw and compressed inputs. The reference exceeded that limit in all three cases. The locked checkpoint contained 121,083,191 live bytes. During lock entry, Smithay’s GLES rectangle draw accounted for 17,637,657 of the 18,739,434 newly allocated bytes. Its sampled allocation paths include Mesa and LLVM.

The CPU replay exposed a separate registration problem. The profiling shim had skipped threads created before a signal-triggered recording began. In 128 desktop damage rounds at 125% scale, the reference captured 43 stack samples while Linux recorded 21.97 CPU-seconds on the llvmpipe worker. Arming worker timers at thread creation yielded 4,470 samples on the same workload. Static Quick Settings callback replays produced 68 and 90 samples over 1,024 rounds. These are measurements of sampling coverage. Runtime timing comparisons require a separate uninstrumented run.

The cadence profiler now offers this measurement through `--cpu-library`. In two consecutive 128-frame samples it waited for the compositor to open and close each numbered profile. Both intervals submitted 128 frames. The first recorded 4,374 samples and the second 4,501. The first interval's median submitted render took 136.15 ms on nested llvmpipe. Linux recorded 17.21 of 17.69 process CPU-seconds on the software rasterizer. Gperftools attributed 96.39% of samples to anonymous or JIT code. The profiles identify a worker-level cost but cannot resolve individual generated shader instructions.

The CPU column ranks the first active desktop damage interval. The memory column ranks the confirmed lock checkpoint. Both use disjoint owner attribution.

| Rank | CPU owner | Samples | Live heap owner | Bytes |
|---:|---|---:|---|---:|
| 1 | Anonymous / JIT code | 4,216 | render_thread::Render::new | 41,725,735 |
| 2 | Mesa Gallium | 60 | effects::Blur::update | 38,518,112 |
| 3 | presentation::Graphics::submit | 21 | wallpaper::Wallpapers::new | 9,443,004 |
| 4 | main | 18 | scene_motion::Stage::draw | 7,633,384 |
| 5 | effects::Blur::update | 16 | effects::Blur::new | 5,751,384 |
| 6 | libc.so.6 | 8 | Mesa Gallium | 4,475,564 |
| 7 | client_scene::WindowContent::prepare | 4 | scene_motion::Stage::prepare | 3,686,936 |
| 8 | profiling::FrameTrace::record | 4 | client_scene::WindowContent::prepare | 3,525,068 |
| 9 | effects::Blur::draw_scene | 4 | effects::gaussian::compile | 3,043,156 |
| 10 | scene_motion::Stage::draw | 3 | image_effect::transfer | 1,050,712 |

The normal full-session recorder also completed. A client that exited mid-interval left a readable CPU profile and a failure report. Raw and compressed stack tables matched across these paths. All 74 profiler tests passed, including worker registration, mixed checkpoint formats, truncated input and inline-frame attribution. This change affects developer profiling tools. The application and compositor binaries used in these measurements are the same builds as in the lock filter replay. Physical GPU timing and energy remain unmeasured.

## Clearing the secure framebuffer

The allocation profile above identified the first black frame as an expensive user of Smithay’s solid rectangle program on llvmpipe. Replaying the same private Wayland lock with an EGL entry-point probe counted one draw and zero framebuffer clears before the change, then zero draws and one color clear. Both produced 921,600 opaque black pixels. Pixel contents and the previous GL clear color were checked separately on an RGBA target.

Each uninstrumented nested trial starts a fresh shell with a private shader cache, a Gaussian-blurred panel and an RGB image effect. The figures below use the median of five paired trials in alternating order, with three CPUs available to the fixture. The two heap checkpoints bracket lock entry in a separate session per build. The final three rows use three paired GLES 3.0 runs that map, move, restack and detach overlapping subsurfaces.

| Measurement on llvmpipe | Rectangle draw | Full framebuffer clear |
|---|---:|---:|
| First secure frame, ms | 72.22 | 2.69 |
| Secure composition, ms | 66.19 | 0.37 |
| Locker confirmation, ms | 104.33 | 25.27 |
| First resumed desktop frame, ms | 24.57 | 26.70 |
| Unlock to desktop client callback, ms | 26.36 | 28.41 |
| Lock-entry allocations, bytes | 18,756,102 | 396,953 |
| Allocations attributed to drawing solid rectangles, bytes | 17,658,325 | 0 |
| Live heap at confirmation, bytes | 121,083,159 | 121,066,090 |
| First 4,800-pixel repair, ms | 59.06 | 119.19 |
| Total submitted lock-frame rendering through that repair, ms | 223.90 | 210.87 |
| Later partial repairs, ms | 1.73 | 2.85 |

The cold-cache first child repaint rose from 59.1 to 119.2 ms. Counting all submitted lock frames through that repaint gave 223.9 and 210.9 ms. A prototype used scissored framebuffer clears for partial repairs too. Its 28 screenshots matched, but the first child repaint still took 118.0 ms and cumulative rendering took 227.9 ms. The shipped path keeps the batched draw for sparse damage.

A second series primed the Mesa shader cache once per build, then started three more shell processes per build with fresh Strata caches. The median first child repaint was 3.77 ms before and 12.26 ms after. Rendering through that repaint took 59.46 and 45.09 ms. These are render-worker times. Lock confirmation also waits for the presentation boundary.

The evidence archive includes the raw checkpoint pair and the complete allocation and live-owner tables for each build. Allocations over an interval include short-lived driver work. The similar live totals illustrate why measuring retained memory alone missed this cost.

At each of GLES 2.0 and 3.0, all 28 nested baseline images matched the revised build pixel for pixel. The workload covers fractional scale, child stacking, partial damage and removal. The callback-only and hidden-client phases submitted zero frames. A two-output virtual KMS run checked 16 readbacks against kernel CRCs, including 12 secure images compared with the prior build. The guest used a test-only startup call to launch the authenticated locker. Physical GPU timing, tile-store behavior and panel presentation latency require hardware measurements.


## Painting an opaque lock surface over a repaired region

The preceding sweep found a cold-cache regression when the locker first mapped two overlapping children. The new edit recorder bracketed that Wayland commit and its callback with acknowledged CPU or heap profiling boundaries. The frame trace identified a single 4,800-pixel repair. In the baseline CPU run, 36 of 37 samples belonged to the session-surface renderer. The GLES trace counted a solid rectangle draw followed by three textured draws. The first solid draw and the first child texture draw each occupied the render worker for tens of milliseconds on llvmpipe.

The revised renderer finds a format-guaranteed opaque layer covering all repair boxes, draws it once at the correct local offset, then draws the layers above it in paint order. The first child repair now uses three textured draws. Damage confined to a 5 × 5 region of the top child fell from four draws to one. Translucent overlays blend over that opaque backdrop. An incomplete import or a repair with no single guaranteed opaque layer covering it takes the black-background path. The initial blank still uses one GLES framebuffer clear.

The following medians come from paired, alternating runs on the shipping nested compositor, pinned to three CPUs on a 1280 × 720 llvmpipe output. Five pairs used fresh Mesa shader caches. A second series primed each build’s Mesa cache once and measured four more pairs with fresh Strata state. Frame times include the render worker’s output submission.

| Measurement | Previous | Revised |
|---|---:|---:|
| Cold Mesa cache, first black frame | 2.92 ms | 2.77 ms |
| Cold Mesa cache, first child repair | 126.58 ms | 62.75 ms |
| Cold Mesa cache, all lock rendering through that repair | 229.58 ms | 159.31 ms |
| Cold Mesa cache, later partial repairs | 2.28 ms | 1.99 ms |
| Primed Mesa cache, first black frame | 3.27 ms | 3.09 ms |
| Primed Mesa cache, first child repair | 11.45 ms | 4.58 ms |
| Primed Mesa cache, all lock rendering through that repair | 46.49 ms | 40.20 ms |
| Primed Mesa cache, later partial repairs | 2.44 ms | 2.35 ms |
| Cumulative allocations during the child repair | 30,902,966 B | 12,487,087 B |
| Live heap after the child repair | 124,700,648 B | 124,682,671 B |

Three additional cold pairs used half-alpha root and child buffers throughout. That tree has no opaque backdrop covering the child repair. Its first repair took 112.12 and 114.04 ms, and later partial repairs took 3.11 and 2.19 ms. The selection pass inspects only the imported lock tree and at most eight repair rectangles per candidate.

The heap figures use two checkpoints in a separate instrumented session per build. The allocation savings are predominantly transient driver work. One textured draw still incurs a first-use cost on a cold Mesa cache. The evidence archive includes disjoint CPU and allocation rankings, original checkpoints and a second profile that records both CPU and heap around a child move.

All 224 paired nested captures matched byte for byte across GLES 2.0 and 3.0. The runs use opaque surfaces, a translucent root, translucent children and a fully translucent tree. The fixture checks premultiplied blending against an independent oracle, including restacking, native and 125% scale, offscreen updates and removal. Every quiet or callback-only phase submitted zero frames. The two-output VKMS run checked 22 primary-plane images against kernel CRCs. On both the connected primary and disconnected secondary, a replacement buffer showed the expected 47 × 23 patch and restoration. Each replacement conservatively repaired the full output. A subsequent damage-only commit against the same attachment repaired exactly 1,081 pixels and preserved the rest of the scanout image. The other secure states matched the preceding build. The guest used one test-only startup call to launch the private locker. Physical GPU timings remain unmeasured.
