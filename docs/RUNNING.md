# Building and running Strata

Run these commands from the root of a Strata checkout.

## Build dependencies

Install stable Rust and the system development packages. On Ubuntu 24.04, the following packages build both the shell and Settings.

```sh
sudo apt-get install build-essential pkg-config libadwaita-1-dev libgtk-4-dev \
  libdrm-dev libegl-dev libegl-mesa0 libgbm-dev libgl1-mesa-dri libgles-dev \
  libwayland-dev libxkbcommon-dev dbus-daemon
```

## Fast local checks

With stable Rust selected and the build dependencies installed, run:

```sh
./tools/check.sh
```

This uses a locked, incremental Cargo check for both `strata-shell` and `strata-settings`. It can run without a Wayland or D-Bus session. For a compositor-only check without the GTK4 and libadwaita development packages, run:

```sh
cargo check --locked --bin strata-shell
```

## Nested Wayland session

Use a Linux Wayland desktop with EGL/OpenGL ES and libxkbcommon installed (including `libxkbcommon-dev` for linking). The native renderer needs GBM development headers and libraries (`libgbm-dev` on Debian). Install the GLib/GIO development libraries for D-Bus integration (`libglib2.0-dev` on Debian) and Rust stable (edition 2024). Weston supplies the optional `weston-terminal` demo client.

```sh
cargo build --release
cargo run --release -- --command weston-terminal
```

For an optimized development build, run `cargo run --profile preview`. The preview profile compiles Strata at optimization level 2 and caches its code generation across edits. Dependencies use Cargo's release settings. To run Settings with the same profile, use `cargo run --profile preview --features settings-app --bin strata-settings`. Cargo stores these builds in `target/preview`.

Install `dbus-daemon` for native app appearance integration. Strata uses the installed portal broker when available and provides the Settings portal directly on its private bus otherwise. Strata creates a private application bus for its nested session. Apps launched from the overview, Run Command or `--command` inherit it. For an app started from another terminal, source the exact environment path printed by Strata, then launch the app in that terminal.

```sh
. /path/printed/by/strata/environment
your-wayland-application
```

`--shared-session-bus` uses the existing session bus and its portal configuration. In this mode Strata starts with the GNOME color scheme. Changes from Quick Settings or Strata Settings update the shared GNOME preference, and external changes update Strata. The default private session keeps its own color scheme and publishes it to apps through its Settings portal. `STRATA_PORTAL_EXECUTABLE` can point to a broker installed outside the standard libexec directories. Close the host window to exit.

Strata was previously named Aurora. On first launch, the shell and Settings migrate the Aurora configuration and notification-state directories when a Strata profile does not already exist.

## Building Settings

Install GTK4/libadwaita development packages (libadwaita >= 1.4), for example `libgtk-4-dev libadwaita-1-dev` on Debian, then:

```sh
cargo build --release --features settings-app --bin strata-settings
./target/release/strata-settings
```

Run the settings app on your host desktop or inside Strata with `--command /absolute/path/to/strata-settings`. It provides color scheme, background blur, and blur radius controls. Settings are saved atomically to `$XDG_CONFIG_HOME/strata-shell/settings.json` (default `~/.config/strata-shell/settings.json`) and reloaded by Strata within one second. Invalid updates leave the last valid configuration active. The application reports save errors. Client application styling is independent.

A desktop entry is provided at `data/io.strata.Shell.Settings.desktop`; install it in `~/.local/share/applications` after putting `strata-settings` on PATH.

## Native GNOME applications

Strata launches installed desktop applications through the app grid. On Debian 13, install the native GNOME application set with the following command from the source directory.

```sh
sudo apt-get install --no-install-recommends $(cat data/gnome-apps.debian)
```

The default dash includes Console, Files, Calendar and Strata Settings. The set also includes Clocks, Weather, Maps and the other desktop utilities listed in the package manifest. Camera, scanning and disk management use the device access and system services supplied by the host.

## Native DRM/KMS session

To run without a parent compositor, select an active connector on a dedicated DRM card. Strata needs DRM master and uses the current mode. This backend currently serves Wayland clients and accepts startup options such as `--quick-settings`. Physical input, seat switching and activation of new connectors are still under development. SIGTERM or Ctrl+C exits and restores the original plane configuration on every selected controller.

```sh
target/preview/strata-shell --kms /dev/dri/card0 DP-1
```

To mirror the desktop, append `--mirror HDMI-A-1` for the second connector. Repeat the option for additional connectors on the same card. Their active modes must have the same pixel dimensions. Wayland clients see one output named after the first connector and paced at the slowest selected refresh rate. The shell submits one framebuffer to the group and waits for every controller to finish before reusing it.

To extend the desktop onto another active connector, use `--extend`. Each new logical monitor starts to the right of the previous monitor and uses its own current mode, refresh rate, fractional scale, renderer and presentation clock. The first group owns the panel, overview and popovers. Other monitors show the shared workspace, wallpaper and their own lock surfaces. Each `--mirror` joins the preceding group.

```sh
target/preview/strata-shell --kms /dev/dri/card0 DP-1 --extend HDMI-A-1
```

For example, adding `--mirror DP-2` to that command mirrors HDMI-A-1 onto DP-2 while DP-1 stays independent. The launcher requires unique connector names and active modes on one DRM card. A new configuration starts in a horizontal row. In **Strata Settings → Displays → Configure monitors**, drag a monitor until its edge snaps to a neighbor, or choose a side from the position control and select **Apply Changes**. Strata remembers the arrangement for that set of logical monitors and primary connector. Choose **Monitor scale** to set an independent fractional scale or use the display default. The editor updates the logical monitor map before you apply. Relative placement and scale are saved together. Mirrored connectors share one scale. Select **Resolution and refresh rate** and press **Preview** to test a mode on the selected monitor or mirror group. **Keep Changes** saves it for future sessions. **Revert** restores the previous mode. The compositor restores it automatically after 20 seconds if the editor exits or you leave the preview unconfirmed. If a configured monitor is unplugged, its windows move to a surviving monitor. The panel follows the first connected group in launcher order. A mirror stays active while any member remains connected.

For a dedicated VKMS guest, add `--allow-software-rendering` and use its connector name (typically `Virtual-1`). The renderer opens EGL on the selected card with GBM and can fall back to a matching EGL device. A fullscreen client with an opaque XRGB8888 or XBGR8888 DMA-BUF can use the primary plane when its raster maps one-to-one to the output. At fractional scales the physical mode can end inside the last logical row or column. KMS samples just the visible portion of that raster. A single opaque DMA-BUF subsurface above that client can use an overlay plane. Strata submits both buffers and the child’s position together after the kernel accepts the layout. Shell UI, popups, clipping, additional children, color effects and screen capture use GLES composition. If the driver cannot import the scanout slots for a mode, Strata checks that it can read the GLES stage and map both slots, then copies only the repaired rectangles. Software-rendered test sessions use this readback path by default.

The GLES renderer caches linked programs across launches under `$XDG_CACHE_HOME/strata-shell/gles-programs-v1`, defaulting to `~/.cache`. Both the nested and native backends use this cache when the driver supports program binaries. Set `STRATA_PROGRAM_CACHE=0` for a source-link comparison.

The KMS profiler can test a committed Wayland client DMA-BUF on a selected output. A VKMS regression exercises page flips, buffer release and pixel capture for both primary and overlay planes. [KMS profiling and writeback instructions](../tools/profiling/README.md#checking-kms-plane-assignments)

## Display configuration and fractional scaling

**Settings → Displays → Graphics → Display scale** follows the Wayland host in nested mode. In a native session, **Automatic** shows the scale calculated from the primary connector’s active resolution and physical size. A mirror group uses that connector’s scale for all mirrored displays. Missing physical dimensions or an aspect ratio reported as a size default to 100%. Select a percentage to override the default, or select Automatic again to restore it. The native output keeps its physical display mode. Strata advertises `wp_fractional_scale_v1` and `wp_viewporter`, sends updated preferences to existing surfaces and advertises a rounded-up integer scale through both the version 6 surface preference and the output scale event. Shell text, icons and controls are rasterized at the output scale, while windows are configured in whole logical units. Absolute pointer and touch input use the physical display extent and the fractional scale.

**Configure monitors** edits the physical host layout through Mutter DisplayConfig. Choose the resolution, refresh rate, scale and primary display, turn outputs on or off, drag monitors to snap their edges together, or select **Mirror displays**. The editor uses modes reported by each connected monitor. Applying tests the proposed layout with Mutter and requests its persistent-change confirmation. The host handles confirmation and rollback. Strata still presents one nested output. Hosts without Mutter do not expose this arrangement editor’s backend.

## Refresh rate and frame buffering

Fullscreen clients stay centered on their chosen display while they resize. Black borders fill the space around smaller windows, including while a client prepares its next buffer after a display scale change.

Use **Settings → Displays → Graphics** to switch a compatible host monitor between its fixed and variable refresh modes. The change applies to that physical monitor for the current host session. Strata communicates with Mutter DisplayConfig or the native Sway and niri IPC sockets. On Mutter it requires matching modes for the active resolution, refresh ceiling and scale. Start Strata with `--fullscreen` on hosts that require fullscreen for adaptive sync.

In a native KMS session, **Settings → Displays → Graphics → Variable refresh rate** has a control for each independent output or mirror group. Choose **Use initial display state** to preserve each controller’s startup setting, or choose **Enabled** or **Disabled**. The subtitle reports the accepted state and any driver rejection. Strata remembers the preference by primary connector and restores the original controller properties when the session closes normally.

Dynamic triple buffering is enabled by default. When a frame misses its refresh budget, Strata allows one more scene snapshot in flight. GLES fences allow up to three composition targets to be reused across busy frames. Frame feedback stays ordered, and screen capture and session-lock frames are serialized. In a nested session, EGL and the parent compositor own the final presentation buffers. On native KMS, Strata can draw the next queued scene into its retained GLES target while a previous flip is pending. A dedicated worker releases presentation feedback when every mirrored display reports that flip. Moving the shell to a host monitor with a different reported refresh rate updates frame pacing. Clients receive Linux DMA-BUF device, format and modifier feedback when EGL identifies the render node.

Displays → Configure monitors supports drag snapping or keyboard selection of a position relative to another monitor. Scale, resolution and orientation changes preserve adjoining edges where the new geometry permits. Mirrored outputs share their orientation.

## Rendering and profiling

The Wayland/input loop prepares scene snapshots and accepts client requests. A dedicated `strata-render` thread owns EGL, GLES, DMA-BUF imports, render targets, blur, animation sampling and presentation. On native displays, it submits changed framebuffer rectangles to primary planes that support DRM damage clips. The worker can advance the retained scene between updates, while configuration reads and package operations run on background workers.

## GLES acceleration and blur

Window-switcher badges use a packed GLES texture atlas. Several windows can sample the same icon, including when the badges overlap. Moving the badges reuses their texture. In the six-window 125% replay, six distinct icons needed 86,400 upload bytes and six copies of one icon needed 14,400. Both drew in one call per selection.

- Client windows and cached shell textures are composed by GLES.
- Linux DMA-BUF v3 advertises renderer-supported formats and validates buffer imports before acknowledging clients. Compatible clients can share GPU buffers; SHM clients still require texture uploads.
- Native background blur captures the client scene to a reusable GPU texture, applies the selected separable Gaussian-style filter or dual-Kawase texture pyramid, then composites the translucent panel or overview over it. Ordinary composition and blur stay on the GPU. Explicit screenshot and recording requests read back their target.
- Blur textures are allocated on output resize and filtered again only when scene damage or the radius changes. Blur is enabled by default and configurable from 1–24.
- On hardware GLES, the switcher draws application names, the selected window title, and titles below grouped previews through a retained glyph atlas when their ink fits the foreground layer. Full-size Yaru icons in the application switcher and icon-only window switcher share a second atlas. Software GLES paints these icons and captions into the shell raster by default. Other shell text and rounded shapes use cached CPU rasters. GTK chooses the renderer for standalone applications.
- Startup prints `GL_RENDERER` and rejects known software renderers unless `--allow-software-rendering` is supplied for testing. A driver string alone is not a performance benchmark.
- `--overview` starts in overview for repeatable visual tests.

The Linux recorder measures process CPU time and resident memory and supports separate gperftools CPU and heap recordings. See the [profiler and replay instructions](../tools/profiling/README.md) and [measured hotspot rankings](PROFILING-RESULTS.md).

## Verification

The README screenshots were captured on December 7, 2026, from a nested Weston session at 2560 × 1440 and 175% scale using Mesa llvmpipe. Pass `--allow-software-rendering` to reproduce this on a test host without a GPU. Quick Settings shows the services and devices available in that session.

The [build workflow](../.github/workflows/ci.yml) includes the shell and Settings tests, GLES 2 and 3 framebuffer checks, and profiler tests. For physical GPU and display testing, see the [renderer validation instructions](../tools/profiling/README.md).

### Vulkan composition check

Build with `cargo build --locked --features vulkan --bin strata-shell`. On a software Vulkan device or a host without a render node, run `target/debug/strata-shell --check-vulkan --composition` to check offscreen drawing and readback. Under a Wayland host, `--check-vulkan --nested --composition` also exercises FIFO presentation. Both require Vulkan 1.3, dynamic rendering and synchronization2.

The composition probe also compares five instanced rounded shapes against the shell raster at 100%, 125%, 150%, 175% and 200%. It covers clipped white dash indicators, overlapping translucent fills and inset borders. See [ADR 050](RFC-001-IMPLEMENTATION.md#adr-050--batch-rounded-fills-and-borders-without-changing-solid-quads) for the blend rounding check.

The probe also draws 15 multi-page icon scenes. The validation script below includes the real caption-glyph variant, which needs a usable sans-serif font. Both sequences move existing assets and then replace their contents at five scales. Moves must not reupload the atlas. See [ADR 051](RFC-001-IMPLEMENTATION.md#adr-051--share-the-switchers-immutable-icon-and-glyph-pages-with-vulkan).

This opt-in check does not test Linux external memory or semaphore support. Use `--check-vulkan` for the full interop probe, or `--check-vulkan --dmabuf DRM_NODE` for the GBM round trip. Neither the default probe nor the live presenter falls back to composition-only checks.

To run the synthetic scene and the retained Wayland SHM replacement fixture with synchronization validation, point `VK_DRIVER_FILES` at one ICD manifest, for example:

```sh
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json dbus-run-session -- ./tools/check-vulkan.sh
```

The validation layers must be installed. The script checks that the loader inserted the Khronos device layer and fails on validation errors or synchronization hazards. Adjust the filename for your distribution.

For a GPU with a matching render node, add `--dmabuf` to check real PRIME descriptors, including imported texture sampling, sync_file exchange between two logical devices on the same GPU, and per-buffer Wayland release after detachment. The fence check requires a linear control image and also tests every available explicit modifier that the producer can copy into and the consumer can sample. The output check rotates two linear XRGB8888 DMA-BUFs and compares the whole result with an independent CPU reference after both full and partial repairs. It needs a GBM/EGL stage shared with Vulkan, linear color-attachment support and Linux external memory/semaphore support. The command opens the render node, not the primary KMS device.

```sh
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.x86_64.json dbus-run-session -- ./tools/check-vulkan.sh --dmabuf /dev/dri/renderD128
```

On render nodes supporting DRM timeline syncobjs and eventfd, append `--timeline` after the render node to exercise a Wayland client's explicit acquire and release points through an offscreen Vulkan draw. The client uses a separate DRM file descriptor. When a matching primary node is reported, the test also checks a detached XRGB client with a moving translucent SHM child in two rotating native-compatible Vulkan output images. It compares the images after a full black interlude, checks upload reuse and verifies the release point. It never opens the primary node or starts a native session.

Set `STRATA_TEST_TIMELINE_STRESS=1` on the same `--dmabuf … --timeline` command to run 16 client and renderer teardown cycles in one process. The 100% and 150% render workers consume different subsets of the committed snapshots. The final scaled frame checks that the release is still pending after the other renderer exits. The test compares all output pixels and reports the descriptor range after two warm-up cycles. This requires Linux procfs; it does not test two physical GPUs or physical refresh timing.

The profile watcher has a separate teardown check. It launches its own temporary D-Bus, exercises subscription delivery and counts descriptors in the test process. Run the exact test alone so other tests do not affect that count.

```sh
cargo test --locked --lib -- power_profiles::teardown::private_profile_subscriptions_retire_with_their_context --ignored --exact --nocapture
```

For **headless nested** tests install Weston with GL and kiosk-shell support, the Khronos validation layers, and `dbus-run-session`. The following commands use the debug build made above (or set `STRATA_SHELL_BIN` to another build). Each run starts a private GL Wayland host, a nested Strata compositor and the diagnostic client. It does not connect to the desktop's Wayland socket. The outer EGL host must support hardware rendering even when the Vulkan client uses software.

```sh
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.x86_64.json ./tools/check-vulkan-nested.sh --bridge
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json ./tools/check-vulkan-nested.sh
```

Set `STRATA_TEST_BRIDGE_RESIZE=1` on the `--bridge` command for a repeated real-window resize check. It requires a resizable host surface and `/proc/self/fd`. Each presenter changes extent 24 times, requires partial repairs at each new size, checks the entire readback, and reports the descriptor range after warm-up. The private nested host permits the requested sizes; a host forcing maximization may refuse them.

With `--bridge`, the script checks both blit and sampled presentation, including partial repairs, translucent pixels and swapchain replacement. The sampled check repeats this sequence for each explicit ARGB8888 layout shared by EGL and Vulkan that GBM can allocate and GLES can bind. It prints the modifier and plane count for each run. Unavailable producer layouts are reported as skipped; an import or pixel-check failure fails the test. To run SHM and DRM timeline clients against the default backend and a second Strata desktop using sampled presentation:

```sh
cargo build --locked --example client-buffer-sync
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.x86_64.json ./tools/check-vulkan-nested.sh --bridge --render-node /dev/dri/renderD128
```

These tests require a compatible render node. The software-only Vulkan check skips the bridge and does not establish DMA-BUF support.

To compare live client pixels, install Python 3 with Pillow and Weston's `weston-screenshooter`, then run the following with the same two debug binaries. This enables Weston's debug protocol **only** on a disposable headless display. Do not enable it on a desktop.

```sh
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.x86_64.json ./tools/check-vulkan-nested.sh --client-pixels
```

Add `--render-node /dev/dri/renderD128` after `--client-pixels` to test a fullscreen Wayland client with explicit synchronization before the client-tree checks. The fixture compares 98 states: a PRIME gradient, padded XRGB8888 SHM replacements, stacking and clipping with translucent children, all eight Wayland orientations, an integer crop, filtered resampling and an ARGB root, and a return to a single XRGB image followed by 14 child-only changes, eight coverage states, nine XDG menu states, seven ARGB coverage changes, 13 single-pixel color states, 14 blend and recovery states and 12 XDG window geometry changes. A menu, its subsurface and a nested translucent popup must disappear when their roles are destroyed. The ARGB checks alternate complete coverage, a one-pixel hole and a nearly opaque multiplier. Opaque neighbors must hide a lower tile without losing its latest content when a one-pixel gap opens or a cover becomes translucent. It checks changed and repaired pixel counts for the child moves, clipping, rotation and local patches. It checks every RGB pixel and requires a new submitted frame on the expected route for each image. A second client alternates full and half-size PRIME allocations at the same logical size. The test verifies host pixels, the selected route and release points, disconnects one client while mapped, and reports the test compositor’s descriptor range after warm-up.

To check the client's actual Wayland preferred scale, viewport sizing, GPU route and pixel coverage on five independently configured desktops (100%, 125%, 150%, 175% and 200%), run the following. Full-resolution PRIME gradients must be sampled at 1:1, trimming only the rounded right and bottom overhang. On a sampled presenter, half-resolution controls must use Vulkan linear filtering. This check requires linear filtering on the explicit client layouts; unsupported combinations in a normal session use GLES. Four SHM orientations follow the last PRIME frame at each scale. The host must show the raster rotated before the output crops its right and bottom edges.

```sh
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.x86_64.json ./tools/check-vulkan-nested.sh --client-scales --render-node /dev/dri/renderD128
```

Set `STRATA_TEST_SOLIDS=1` on the scale check to append 39 color, blending and XDG window geometry frames to each run. The test checks clipped and moving single-pixel colors, 32-bit channel precision, SHM siblings below and above a translucent root, fallback at 17 visible attachments and recovery at 16. The last 12 frames check a centered smaller window, a sibling peeking into its margin and a gradient extending past the screen. Moving only the XDG geometry must not reupload the texture. Only actual SHM buffers may contribute to the upload count.

The churn client compares v3 modifier events with default and per-surface DMA-BUF feedback at versions 4, 5 and 6. In sampled mode with explicit synchronization and matching render nodes, the first tranche prefers layouts that passed a bounded GBM, Vulkan and GLES import probe. Other GLES layouts remain available. These are sampling preferences, not promises of direct scanout.

Set `STRATA_TEST_MODIFIERS=1` on the same command to rotate through the host's explicitly advertised XRGB8888 modifiers instead of testing only linear buffers. This optional check needs a render node with linear and at least one tiled layout that GBM can map and Vulkan can sample. The 36-frame fixture covers up to 12 layouts. Set `STRATA_TEST_ARGB=1` to use ARGB8888 and declare the whole logical destination opaque. This can be combined with modifier rotation, damage and moving children, but not with `STRATA_TEST_XBGR=1` or `STRATA_TEST_PRIME_VIEW=1`. A missing layout, failed allocation, unexpected fallback, mismatched pixel or incorrect release fails the check rather than silently substituting a linear buffer.

Set `STRATA_TEST_ARGB=blend` with `STRATA_TEST_PRIME_CHILDREN=2` for a half-alpha PRIME root. One synchronized layer alternates between moving below that root and covering the full stack, while a second translucent layer remains above the root. Add `STRATA_TEST_OPACITY=1` to change their multipliers without attaching new buffers. The check also accepts distinct SHM siblings or one PRIME and one SHM child. Add `STRATA_TEST_XBGR=1` to supply an ABGR8888 root instead of ARGB8888. Do not combine this case with aliased children or a cropped viewport.

Set `STRATA_TEST_MIXED=1` on the same command to add two moving, restacking SHM overlays to the synchronized PRIME root. Their overlap checks premultiplied alpha against an opaque child and the PRIME content. The verifier checks the expected route and requires movement-only frames to reuse the child textures. Combine it with `STRATA_TEST_MODIFIERS=1` to exercise tiled roots in the same run.

Set `STRATA_TEST_NIGHT_LIGHT=1` on `--client-scales` to check fullscreen sampled presentation at 4000 K. The verifier applies the expected gains after composing the reference layers. Red must match exactly. Green and blue allow one code of blend rounding. Combine with `STRATA_TEST_MIXED=1 STRATA_TEST_PRIME_DAMAGE=1` to check partial repairs with synchronized overlays. Changing the display adjustment forces full output damage while preserving reusable client textures. Direct plane scanout requires neutral output settings. With Vulkan KMS enabled, adjusted fullscreen scenes can use sampled composition into the output slots.

Set `STRATA_TEST_PRIME_DAMAGE=1` on `--client-scales` to keep a one-to-one viewport throughout each run. Each fresh PRIME buffer changes a 37×29 patch in the lower-right corner. The check requires exact changed area with a single layer, bounded extra damage for moving overlays with `STRATA_TEST_MIXED=1`, and at least one partial swapchain repair. Include `STRATA_TEST_MODIFIERS=1` to change the layout under an otherwise identical surface mapping. Run the ordinary check separately for scaled allocations.

Set `STRATA_TEST_PRIME_VIEW=1` on `--client-scales` to test all eight buffer orientations, asymmetric crops, magnification from a quarter-texel offset and single- or double-axis reduction. Ten additional SHM frames check changes to the viewport or orientation without re-upload and small patches including one just outside the crop that contributes to the first visible column. On `--client-pixels`, the same setting adds this fixture to the GLES and blit reference runs as well as sampled presentation. It works with `STRATA_TEST_MODIFIERS=1` and `STRATA_TEST_MIXED=1`; use a separate run for `STRATA_TEST_PRIME_DAMAGE=1`.

Set `STRATA_TEST_XBGR=1` for an opaque XBGR8888 PRIME root with the padding byte set to zero. The producer swaps red and blue in storage, and the verifier still expects the same RGB image. Combine this with `STRATA_TEST_MODIFIERS=1` to exercise the explicitly advertised XBGR layouts, or use it with the mixed, damage or viewport fixtures above.

Set `STRATA_TEST_PRIME_CHILDREN=1` for an explicitly synchronized translucent PRIME child plus an opaque SHM child, or `=2` for both children on separate PRIME allocations. The client holds each child’s initial acquire while the root is ready, then checks each child’s release after removal. Use `=alias` to present two separate child buffers backed by the same opaque PRIME allocation. That negative control requires GLES fallback on every frame, so run it separately from `STRATA_TEST_PRIME_DAMAGE=1`.

Set `STRATA_TEST_OPACITY=1` with `STRATA_TEST_MIXED=1` or `STRATA_TEST_PRIME_CHILDREN=1` or `=2` to change each overlay’s opacity without new buffers, damage or frame requests. The fixture checks transparent XRGB, half-opacity ARGB, both resets and the absence of unnecessary SHM uploads. Use `--client-pixels` to compare all presenters or `--client-scales` for all five sampled scales. Use a separate run for `=alias`, which lacks an ARGB child.

For nested cursor tests, use Weston 15 with its development headers, a C compiler, pkg-config, Python 3 and the same two debug binaries. The script loads a test module **only on a private headless host with a fake seat**. It checks the submitted cursor buffer, hotspot and callback at each step, not the user's desktop. No screenshot tool or DRM primary node is used.

```sh
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.x86_64.json ./tools/check-vulkan-nested.sh --client-cursors
```

Set `STRATA_TEST_CURSOR_OPACITY=1` for three extra state changes on the thirteenth cursor attachment instead of replacing it: halve the multiplier, make the cursor transparent, then destroy the modifier. The same 16 callbacks and host buffer checks must pass.

To check a lock transition while an explicitly synchronized fullscreen app has a pending frame, use the **private headless host** below. This needs the client example, Pillow, Weston 15 development files, `weston-screenshooter`, a C compiler, `wayland-client`, `wayland-scanner` and the staging session-lock XML from `wayland-protocols` (or set `STRATA_TEST_LOCK_XML` to its absolute path). The script builds a disposable test keyboard and locker inside the private runtime directory. It uses neither your desktop’s seat nor an installed locker. A nested lock does not protect your host desktop.

```sh
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.x86_64.json ./tools/check-vulkan-nested.sh --client-lock --render-node /dev/dri/renderD128
```

Prefix the `--client-lock` command with `STRATA_TEST_LOCK_INDICATOR=1 STRATA_TEST_PRIME_CHILDREN=2 STRATA_TEST_PRIME_DAMAGE=1` to lock over a sampled PRIME tree with a visible brightness indicator. The private keyboard drives a mock backlight. The verifier checks the indicator bounds and combined Vulkan submission before F8, black pixels at lock confirmation and a fully repainted client without stale feedback on unlock. The GLES and blit control runs retain the ordinary lock sequence.

Use the same private Weston lock fixture with Python GTK 4 bindings to compare two live windows at 100%, 125%, 150%, 175% and 200%. The mock backlight returns a pending response after the switcher opens. The test checks the combined foreground and waits for the indicator to disappear. It then moves the selection, checks partial damage and retained Vulkan repair, captures the visible switcher with Alt+F9, dismisses it with Escape, then reopens it and locks with Alt+F8. It checks sampled Vulkan foreground routing, compares host RGB with GLES, checks for black immediately after lock confirmation and waits for desktop resume. The comparison excludes the panel clock and allows a one-code RGB difference inside the central switcher region and the lower indicator region while visible. After dismissal it requires exact RGB outside the clock.

```sh
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.x86_64.json ./tools/check-vulkan-nested.sh --switcher-lock
```

Set `STRATA_TEST_NIGHT_LIGHT=1` on the same command to exercise the display-only 1700 K transform. The host must show zero blue while the saved screenshot retains blue. The test checks green against the unadjusted capture multiplied by the expected white-point gain, with one code of rounding tolerance across the output. The red channel follows the neutral comparison rules.

Run `./tools/check-vulkan-nested.sh --indicator` with the same `VK_DRIVER_FILES` setting to test the brightness overlay on the private Weston seat. At each of the five scales, the fixture advances the mock backlight to 47%, replaces the visible indicator at 52% and saves a screenshot with F9. With `STRATA_TEST_NIGHT_LIGHT=1`, blue must disappear from the display and remain in the saved indicator. It compares the bottom 260 pixels of the host against GLES within one RGB code, checks the exact indicator bounds and partial repairs, then requires the original pixels to return and indicator damage to stop after the fade.

Set `STRATA_TEST_INDICATOR_CLIENT=1` for a fullscreen GTK 4 client (requires Python GTK 4 bindings). The client repaints from blue to red while the 47% indicator stays visible. The test compares the repainted scene against GLES and checks that the new background remains after the indicator fades. Both variants require sampled Vulkan foreground presentation to resume after the F9 capture.



The test verifies blanking, translucent widgets, movement, stacking, removal, background callback and release deferral, and the first resumed sampled frame. The private test keyboard also attempts a screenshot while locked and triggers another after unlock. Only the latter may save a PNG. The verifier checks it against the resumed client and confirms that sampled composition restarts after capture. To exercise partial updates and mixed-buffer cache recovery, prefix that command with `STRATA_TEST_MODIFIERS=1 STRATA_TEST_PRIME_DAMAGE=1 STRATA_TEST_PRIME_CHILDREN=1 STRATA_TEST_ARGB=blend STRATA_TEST_XBGR=1`. Do not combine this test with the independent opacity-edit sequence.

The [client tree verifier](../tools/profiling/verify-idle-tree.py) checks seven child/popup states and fourteen sibling stacking and damage states at 1280×800 and 100% scale on each of three desktops: GLES, Vulkan blit and Vulkan sampled presentation. The script then compares each Vulkan screenshot with the corresponding GLES screenshot. It reports exact matches separately from differences confined to the 192×32 panel clock area. Any other RGB difference fails. Screenshots and private test sockets are removed on exit.

## Provenance

Compositor plumbing derives from Smithay's MIT-licensed `smallvil` example. Vendored Smithay revision: `840be4e6db402d2c3d92e624955e805a68604454`. Local adaptations include Wayland-only Winit, the nested window title, synchronized buffer lifetimes, subsurface-role destruction notifications, damage tracking and fractional opaque-region mapping. See `vendor/smithay/LICENSE.txt` and `assets/ADWAITA-FONTS-LICENSE`. Rust dependency resolution is pinned by Cargo.lock. This is an independent experiment, not a GNOME project.

### Experimental native Vulkan transfer

GLES remains the default. On a **dedicated test card** with active outputs, a build with `--features vulkan` can add `--vulkan-kms-present` to an existing `--kms` command. Do not run a native session on a card owned by your desktop. This is not a nested flag. It cannot be combined with either WSI option or forced GLES transfer. Hardware direct scanout and eligible overlays take priority. If they cannot present a fullscreen client, the Vulkan output can draw the same bounded client trees as the [sampled nested path](#experimental-nested-vulkan-presentation) into two rotating output images. It waits for all producer fences and completes its GPU reads before committing the image. Leaving an active direct plane goes through ordinary composition first. The shell, unsupported clients and capture still use a GLES stage transferred by Vulkan. During transfer, Vulkan can blend settled switcher icons and glyphs or a media indicator over the stage. A media indicator can also be drawn directly over a sampled fullscreen client tree after any active direct plane has retired. Capture and magnification keep those layers in GLES. Both transfer and sampled-client paths apply Night Light and software brightness after composition. The original stage and client textures retain their unadjusted colors for capture and subsequent frames. Set `STRATA_PROFILE_KMS_COMPOSE_ONLY=1` to disable both plane and sampled-client shortcuts.

Check the log for `KMS presentation: GLES stage to Vulkan DMA-BUF` or a per-output fallback reason. With `STRATA_PROFILE_KMS_FRAMES` enabled, look for `vulkan-client` for a sampled client tree or `vulkan-dmabuf` for a GLES stage transferred by Vulkan. `dmabuf` and `readback` are GLES. A run with only `direct` or `overlay` flips does not establish that the Vulkan route was used. The [render-node test](#vulkan-composition-check) can exercise the GPU handoff without controlling a display, but it does not test native flips.

### Experimental nested Vulkan presentation

In a Wayland session, run `cargo run --locked --release --features vulkan --bin strata-shell -- --vulkan-present`. The startup log names the selected GPU. This uses a Vulkan blit. Replace `--vulkan-present` with `--vulkan-sampled-present` to draw the same shared image directly into a swapchain color attachment using a textured quad. Both use GLES for the shell and Vulkan for presentation.

The sampled option can also draw a fullscreen client directly into the swapchain, without a GLES composition pass. The opaque root may be an XRGB8888 or XBGR8888 DMA-BUF with a supported explicit layout and acquire point, or an XRGB8888 SHM buffer. A premultiplied ARGB8888 root is also eligible for either storage type, and ABGR8888 for DMA-BUF only. An opaque region covering the whole destination allows replacement only if the opacity is unattenuated and filtering cannot sample outside the region. For a lone fullscreen stack without wallpaper, smaller or translucent roots instead blend over black and any visible lower subsurfaces. Inset window geometry can move the surface offscreen while preserving the crop. Other backgrounds require opaque coverage or GLES. Both can have XRGB8888 or premultiplied ARGB8888 SHM children, or independently synchronized XRGB8888, XBGR8888, premultiplied ARGB8888 or premultiplied ABGR8888 DMA-BUF children. Shared allocations across distinct sampled layers fall back to GLES. A sampled tree is bounded to 16 visible layers and 32 MiB of SHM uploads. All eight buffer transforms and integer crops work at unit texel scale. Resizing and fractional source coordinates require linear filtering support on the actual image layout. XDG popups, nested menus and their subsurfaces share the same stack and limits. Single-pixel buffers use solid draws in the same stack and require full opacity to omit the backdrop. The sampled nested presenter can blend a media indicator over a fullscreen client tree. Unsupported filters or imports, other shell overlays, capture and effects retain the GLES path. Direct scanout still excludes windows with popups. This is still a draw, not direct scanout.

Both require a shared render node, Vulkan DMA-BUF and sync_file support, and a compatible Wayland swapchain. The live nested presenter requires `VK_KHR_present_id` and `VK_KHR_present_wait` with both features enabled. It prefers MAILBOX and falls back to FIFO. A full lock transition waits up to two seconds for presentation; failure stops the worker without confirming the lock. Blit requires a linear ARGB8888 GBM buffer. Sampled presentation prefers linear but can also use explicit non-linear layouts that EGL can render to and Vulkan can sample. Unsupported configurations report an error. Omit the flag to use the default GLES path. Neither option supports native KMS.

## Milestone releases

Push one version tag from verified `main` per medium-sized milestone. For
example, the next alpha for Cargo version `0.1.0` would use these commands.

```sh
git tag -a v0.1.0-alpha.2 origin/main -m "Strata Shell 0.1.0 Alpha 2"
git push origin refs/tags/v0.1.0-alpha.2
```

The numeric version must match Cargo.toml. Tags ending in `-alpha.N`,
`-beta.N` or `-rc.N` publish GitHub prereleases. A plain `vX.Y.Z` publishes
a stable release. After both package jobs pass, Actions publishes the Fedora
RPM, Debian DEB, SHA256SUMS and generated release notes. Branch builds,
pull requests and manual runs only produce CI artifacts.
