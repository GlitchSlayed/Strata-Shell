# RFC 001 implementation record

Baseline commit 3e31538 on main. The [migration](../rfcs/STRATA_VULKAN_RFC.md) and [presentation addendum](../rfcs/STRATA_RFC_001A_PRESENTATION.md) govern this work. The checkout at this revision contains only addendum A. Check upstream for additional specifications before release.

## ADR 001 — Separate dispatch admission from renderer and scanout ownership

Keep one scheduling state per logical output. Dispatch owns client protocol state, shell layout and input. In output_session.rs each accepted worker request has a corresponding FIFO feedback record with a callback boundary and lock epoch. A completion consumes one record. A stale completion cannot acknowledge the new lock epoch. The existing FrameQueue admits one request and permits two after measured pressure for eight recovery samples. This controls dispatch depth only. Preserve the exclusive barrier for lock, capture and offline frames when extracting admission policy.

Host currently couples nested winit and native connectors to EGL creation in presentation.rs. The render worker owns the GLES context, animation clock and buffer-age repair. Keep scene capture and logical output state above the backend boundary. Keep image layouts, per-image repair history and GPU completion below it. KMS page flips in kms/native/flip.rs cover the connector group. GPU completion alone cannot free a scanned-out buffer. Keep acquire readiness, snapshot retention, post-GPU retirement and replacing flips distinct when adding Vulkan. See [rendering ownership](RENDERING.md).

Smithay is vendored at the baseline revision. Its backend_vulkan feature enables ash 0.38 and discovery. The current Strata dependency selects DRM, GBM, winit, Wayland frontend and desktop. The existing Graphics binding returns GLES targets. A successful device probe cannot establish composition support.

## Ordered gates

1. Rebuild the pinned revision, capture nested frame traces and gallery pixels in isolated profiles, record warm and cold variance and inventory native hardware separately.
2. Extract admission, scene, resource and damage contracts around GLES. Compare identical traces and pixels before changing defaults. Keep a GLES-only build.
3. Audit upstream implementations and licenses. Bring up ash device selection, allocator, transfers, deterministic offscreen pixels and nested presentation under validation. Verify teardown and explicit fallback reasons.
4. Exercise SHM and DMA-BUF import, modifier negotiation, external fences, atomic KMS, lifecycle and release under churn. Compare clipping, transforms, fractional scales, cursor, occlusion, scanout and partial repair with GLES.
5. Integrate per-output deadlines, buffering choices, VRR, feedback and bounded telemetry. Test independent clocks and mirrored retirement, then compare all three policies under pressure and idle.
6. Migrate a retained shell slice, then remaining components, GPU materials, text, motion and effect graph. Verify local invalidation, accessibility, interruption, settling and filtered damage on both renderers.
7. Run the RFC section 7 workloads and addendum section 12 matrix. Record measured A/B results, support boundaries, failure recovery and outstanding hardware gaps. Preserve the milestone ownership in addendum section 13.

Each gate requires executed evidence. Device discovery on the development host reports RADV NAVI10 (RX 5700 XT) and llvmpipe, Mesa 26.2.8, API 1.4.354. Native testing requires a dedicated card or VKMS guest.

## Initial nested trace

On Fedora 45 with system Cargo 1.100, build with `cargo build --locked --release --bin strata-shell`. Set XDG_CONFIG_HOME, XDG_CACHE_HOME, XDG_DATA_HOME and XDG_STATE_HOME to separate directories under a fresh temporary root and GSETTINGS_BACKEND to memory. Reuse this root for three runs of `STRATA_PROFILE_FRAMES="$run.csv" timeout 5 target/release/strata-shell --quick-settings` with distinct run names. The first run starts with empty application caches. The host supplied 60 Hz at scale 1, with 1,024,000 pixels in the initial repair. GLES reported radeonsi NAVI10.

| Run | Submitted | Median render µs | p95 µs | p99 µs |
| --- | ---: | ---: | ---: | ---: |
| 1 | 41 | 285 | 476 | 34923 |
| 2 | 48 | 206 | 390 | 19744 |
| 3 | 44 | 287 | 2777 | 99159 |

These are submitted rows of render_us with nearest-rank tails. Each p99 is the sample maximum. The short startup trace includes initial painting and cannot establish a steady-state regression threshold or physical presentation latency.

## Vulkan device bring-up

Build with `cargo build --locked --release --features vulkan --bin strata-shell` and run `target/release/strata-shell --check-vulkan` with an optional DRM primary or render node path. Set `VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation` and `VK_LOADER_DEBUG=layer` to confirm validation was inserted. The probe renders offscreen and exits after readback and device destruction. Normal sessions still use GLES.

Smithay supplies the instance and DRM identity. The probe requests Vulkan 1.3, tests graphics queue availability, dynamic rendering, synchronization2, external semaphore sync FD exchange and individual BGRA8 modifier usage queries. On Fedora 45 validation loaded for RADV NAVI10 and llvmpipe with no reported validation errors. RADV reported five sampled import and five color export candidates, llvmpipe one each. Both AMD node paths matched. Forcing the software ICD with the AMD primary node returned failure. Actual client buffer exchange, surface composition and scanout require separate tests before publishing any of these candidates to clients.

### Offscreen verification

The Vulkan feature uses gpu-allocator 0.28 with dedicated color and readback allocations for this startup check. A graphics command pool records dynamic rendering, an asymmetric red clear on blue, synchronization2 transitions and a tightly packed image copy. A submission fence protects host reads and teardown. The check compares all 6,144 BGRA8 pixels, including alpha.

Run the probe separately for each ICD to avoid one successful device masking failures on another. With Khronos validation installed, run the following on Fedora x86-64.

```sh
export VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation
export VK_LAYER_ENABLES=VK_VALIDATION_FEATURE_ENABLE_SYNCHRONIZATION_VALIDATION_EXT
export VK_LOADER_DEBUG=layer
for driver in radeon lvp; do
    VK_DRIVER_FILES="/usr/share/vulkan/icd.d/${driver}_icd.x86_64.json" \
        target/release/strata-shell --check-vulkan || exit 1
done
```

Both RADV and llvmpipe passed the pixel comparison. Loader traces confirmed the validation layer was inserted for each device. Neither run reported a validation error or synchronization hazard.

### Nested Wayland presentation

Run `WAYLAND_DEBUG=client target/release/strata-shell --check-vulkan --nested` under a Wayland host with the validation environment above. An optional DRM node follows `--nested`. The diagnostic opens a winit window, requires a graphics family with presentation support, verifies the offscreen scene and draws it into a FIFO swapchain. The command pool resets after the submission fence signals. Presentation semaphores belong to individual images and are reused after reacquisition. Device idle is confined to diagnostic teardown.

Both RADV and llvmpipe submitted four presents using three 480×320 images. Wayland traces showed the Mesa Vulkan display queue attaching and committing buffers, including reuse. Khronos validation reported no errors. This checks WSI submission. Physical presentation timing, window resize recovery, desktop scene rendering and client interop remain open.

### SHM upload and retained attachments

The offscreen probe now stages a padded XRGB background into transfer memory before drawing the red rectangle. The worker flushes noncoherent writes and transitions the image from transfer destination to a loaded color attachment. The nested swapchain check still paints its own background.

Run `dbus-run-session -- cargo test --release --locked --features vulkan --bin strata-shell vulkan -- --include-ignored --nocapture` with temporary XDG directories, the validation settings above and one selected ICD per run. The xdg-shell fixture commits a 96×64 ARGB buffer followed by an XRGB replacement with a different pool offset. After the second commit a worker imports both retained snapshots and compares the rendered pixels, including alpha. The packing test exercises padding, invalid stride and pool truncation. Both tests passed on RADV and llvmpipe with no reported validation errors or synchronization hazards.

### ADR 002 — Bound uploads by submission lifetime

The Vulkan diagnostic rotates two persistent submission slots. Each owns a mapped staging allocation, command pool, primary command buffer, acquire semaphore and completion fence. A slot waits for its own submission before resetting its pool or exposing writable bytes again. Noncoherent memory is flushed per dedicated allocation. Binding each allocation to a single slot keeps simultaneously active writes on separate memory objects. Presentation semaphores follow swapchain image indices independently of this ring.

The nested fixture fills and transfers the background through both slots and waits on image acquisition at the copy stage. On both drivers, four Mesa Wayland buffer attachments exercised two trips around the ring on a three-image swapchain. The offscreen fixture waits for each readback because all frames share one verification target. Desktop integration and sizing the ring from measured workloads remain open.

### DMA-BUF and external semaphore round trip

Run `target/release/strata-shell --check-vulkan --dmabuf /dev/dri/renderD128` with the validation environment above, substituting the render node of the selected device. This uses private GBM allocations without acquiring DRM master. The test fills an odd-width ARGB8888 pattern, imports three linear GBM objects using explicit plane layouts, and copies through an intermediate image. Each submission acquires and releases foreign queue ownership. The first exported sync_file feeds a temporary binary semaphore import for the second submission. An already-signaled FD of -1 requires no wait. The final release gates CPU pixel verification.

Ten separate runs on RADV NAVI10 passed all 6,305 pixel comparisons with no reported validation errors. The software ICD rejected the DMA-BUF check because it lacks VK_EXT_physical_device_drm. Both drivers passed the separate nested check. Coverage is limited to linear ARGB8888 on the same GPU. Disjoint allocations are rejected. No Wayland import feedback or scanout capability is inferred from this diagnostic.

### Live nested presentation bridge

The opt-in [nested presenter](RUNNING.md#experimental-nested-vulkan-presentation) shares one linear GBM composition image between GLES and Vulkan on the same render node. GLES exports a fence or waits locally. Vulkan waits separately for that producer and the acquired swapchain image, takes foreign ownership, blits the repair regions and returns ownership. The worker waits for the copy fence before reusing the shared image. This serializes reuse and limits throughput.

Each swapchain image has a presentation semaphore and an age. Missing history forces full repair. Resize replaces the output resources. A suboptimal result schedules replacement on the next bind. An out-of-date error triggers one retry with the existing composition image and fresh swapchain history. Teardown waits for device idle.

The RADV smoke test launched Strata Settings under the nested compositor with Khronos synchronization validation and Wayland client tracing. The trace confirmed repeated host buffer submissions. Forced swapchain failure, interactive resize and latency remain unverified. Client composition, effects and shell drawing still use GLES. This bridge does not qualify the native Vulkan renderer for rollout.

### Bridge pixel verification

Run `target/release/strata-shell --check-vulkan --bridge` on the Wayland host with the validation environment above. This diagnostic additionally requires swapchain transfer-source support. It starts with a blue GLES stage and adds disjoint red rectangles at asymmetric positions. Before each present it copies the repaired Vulkan image into the slot's dedicated buffer. After fence completion and noncoherent invalidation it compares every BGRA pixel with a top-left CPU reference. Halfway through it requests a same-size swapchain rebuild and continues drawing on the existing stage.

RADV NAVI10 passed all 12 frames including six partial repairs with synchronization validation enabled. This establishes orientation and preservation through image reuse and replacement for this pattern. It does not verify physical display output or simulate a driver returning an out-of-date error. The separate nested diagnostic passed on both RADV and llvmpipe.

### ADR 003 — Compile solid primitives with the Vulkan feature

Use Naga at build time to validate WGSL and emit embedded SPIR-V. GLES-only builds omit the compiler dependency. The vertex shader generates a four-vertex strip from the vertex index. Each instance supplies Vulkan clip-space bounds and a premultiplied color. The worker stores the instances after the pixel payload in its existing fence-protected upload slot. Viewport and scissor are dynamic. The pipeline is specific to the target format and outlives all submissions that use it.

The offscreen and nested diagnostics now draw two instances in painter order. The first extends past the top and left scissor edges. The second contributes green with alpha 128/255 over opaque red. Both RADV and llvmpipe passed the 96×64 pixel comparison including the clipped background and blended overlap, then submitted four nested frames with synchronization validation enabled. The live bridge still passed all 12 frames on RADV. The desktop shell still needs integration with the new pipeline.

### ADR 004 — Sample BGRA8 and verify ownership on an isolated host

At base `26448d8`, the Vulkan diagnostics could draw solid rectangles. The new sample pipeline reads a reusable BGRA8 image with a nearest sampler and premultiplied blending. The four frames alternate padded XRGB and ARGB uploads, draw opaque and translucent solids, then draw a clipped, rotated, scaled crop with half opacity. Each of the 6,144 pixels per frame is compared to a CPU reference. Only the half-opacity overlay permits a one-code-point rounding difference per channel. A second test imports old and replacement Wayland SHM snapshots in both slot orders. The production desktop compositor still draws with GLES.

On Fedora 45, Mesa 26.2.8, Vulkan validation 1.4.363 and a locked debug build, the [offscreen and nested checks](RUNNING.md#vulkan-composition-check) passed separately on RADV NAVI10 and Lavapipe. Each ICD passed seven focused tests and five 480×320 FIFO submissions on four swapchain images against a private Strata host inside Weston 15.0.2 (headless GL, kiosk shell). RADV also passed the 97×65 linear GBM copy with sync_file exchange. The Strata-hosted bridge verified 12 frames including four partial repairs and a same-size swapchain rebuild. No validation error or synchronization hazard was reported. Direct bridge runs on the outer headless Weston host instead of Strata timed out on acquisition; this remains a host-specific coverage gap, not evidence for physical presentation.

Readback slots now prefer host-cached GPU-to-CPU memory and include a copy-to-host barrier. Upload slots retain their previous placement. In alternating runs of the baseline and revised debug binaries on the **same private Strata socket**, with validation enabled, measure wall time from invoking `--check-vulkan --bridge` to exit. After one warm-up pair the three baseline diagnostic runs took 4493, 4508 and 4463 ms; revised runs took 279, 286 and 266 ms. All eight runs checked 12 frames and four partial repairs. This is a diagnostic readback measurement, **not** a desktop frame-rate or latency benchmark.

A Fedora 7.3.8-300.fc45 virtual kernel in isolated QEMU guests passed the PRIME ownership fixture with shared and separate NV12 handles. With `STRATA_VKMS_CLIENT_OFFSET=0`, the primary-only and overlay-enabled writeback fixtures matched all 1024×768 RGB pixels. With default nonzero offsets, both failed the primary comparison despite GETFB2 reporting the correct offset. This reproduces the [known VKMS limitation](../tools/profiling/README.md); retain the production direct-scanout exclusion. No physical scanout, hotplug, mixed refresh or additional GPU vendors are certified by these results.

### ADR 005 — Sample imported buffers without a transfer copy

An immutable descriptor can now refer to either an uploaded image or a dedicated DMA-BUF import. Imported images acquire foreign ownership for fragment sampling, then return to GENERAL layout and foreign ownership before the producer can reuse them. A typed access mode keeps the copy, blit and sample barriers distinct. XRGB image views force alpha to one; premultiplied ARGB uses the stored alpha. Unsupported flags, formats, sizes and invalid linear layouts fail before sampling. No additional Wayland formats are advertised.

The [render-node checks](RUNNING.md#vulkan-composition-check) on RADV NAVI10 verified four changing 96×64 XRGB frames and four changing ARGB frames, using the same allocation and descriptor within each format. All 49,152 pixels were checked against the same CPU composition reference as the SHM test. A separate private linux-dmabuf client sent both real PRIME descriptors, detached its surfaces and waited. A render worker sampled the retained buffers after detachment; the test checked each buffer received no early release and exactly one eventual release. The 24 client synchronization tests, both zero-offset virtual writeback configurations and the nested bridge still passed.

These tests cover CPU-produced linear buffers on one device. They do not verify a client-supplied acquire sync_file through the sampled draw, disjoint or YUV images, cross-GPU import, native Vulkan scanout, or desktop scene parity.

### ADR 006 — Exchange explicit fences across sampled draws

`--check-vulkan --dmabuf RENDER_NODE` also opens a second logical device on the **same** GPU. A producer queue copies four distinct immutable inputs into one shared image. The consumer imports its sync_file, samples that image and exports a release. The producer imports the previous release before writing the shared image again; the final release is polled by the verifier. The verifier still waits for CPU readback on every frame. This is a correctness test, not an asynchronous production scheduling path.

Each frame slot owns a lazily allocated exportable binary semaphore. SYNC_FD payload transfers consume successful imports and allow an already-signaled export of -1 without constructing an invalid owned descriptor. Slot retirement protects both semaphores even if export fails after submission. Hosts without the required extensions keep the independent composition-only check.

On the same Fedora/RADV host, twelve separate runs each verified four 96×64 frames, four real acquire FDs and three release FDs returned to the producer. The compositor's pixel checks and Khronos synchronization validation both passed. The corresponding Wayland wire fixture remains a separate CPU-produced buffer test. This does not establish client-supplied syncobj integration on the Vulkan render worker or multi-GPU behavior.

### ADR 007 — Present the retained GLES image through a sampled quad

Keep the default GLES backend and the existing blit override. The separate [sampled override](RUNNING.md#experimental-nested-vulkan-presentation) imports the same linear GBM allocation for fragment reads instead of transfer reads. It draws one vertically inverted texture, scissored to the repair regions. The pipeline replaces all four channels rather than blending premultiplied output into retained swapchain pixels. New images clear before drawing; reacquired images load their previous contents. Only the diagnostics request transfer-source support on the swapchain. No client format advertisement changes.

On RADV NAVI10, three runs of the [private nested fixture](RUNNING.md#vulkan-composition-check) each verified twelve frames on **both** presentation paths, including four partial repairs per path. Each run compared every BGRA pixel with a CPU reference, including half-alpha red patches before and after a same-size swapchain rebuild. Khronos synchronization validation reported no hazards. SHM and render-node timeline clients completed on the default desktop and a second, sampled-presentation desktop. The clients exercised frame callbacks, delayed acquire, repeated attachment and release on destruction.

The scene is still composed by GLES. This is not direct Vulkan rendering of client surfaces, native KMS presentation, or a latency measurement. A completion wait still protects the shared composition image.

The [live desktop pixel check](RUNNING.md#vulkan-composition-check) compares the host-visible results after presentation, not just the swapchain readback. Two runs on the same Radeon compared 84 screenshot pairs against GLES. Of those, 81 matched exactly and three differed only in the panel clock area as the minute changed. The test independently checks the window against its expected SHM colors and geometry, so three equally broken backends cannot pass by matching each other. This covers the 1280×800 nested fixture, not fractional scaling, different hardware or physical outputs.

### ADR 008 — Negotiate explicit layouts for sampled presentation

Choose the internal ARGB8888 stage from the intersection of EGL render targets and Vulkan sampleable, importable modifiers. Prefer the established linear layout. Try other explicit layouts in driver order if the producer cannot allocate or bind a target of the requested size. Never substitute an implicit layout. Once a producer succeeds, Vulkan failures are fatal rather than hidden by a fallback. The blit override still requires linear. No client protocol formats or scanout candidates change.

On RADV NAVI10, each of three [nested bridge runs](RUNNING.md#vulkan-composition-check) exercised all five shared layouts: linear, three single-plane non-linear layouts and one non-linear layout with two memory planes in the same allocation. Across 180 sampled frames and 36 blit control frames, each twelve-frame sequence checked four partial repairs and a same-size swapchain replacement. No layouts were skipped and Khronos synchronization validation reported no hazards. The live SHM and DRM timeline clients passed on both the default and sampled desktops in every run. These checks establish local interoperability, not a speedup or support on another GPU.

The [render-node check](RUNNING.md#vulkan-composition-check) separately intersects transfer-destination and sampled import capabilities, since two logical devices create different images from the same allocation. Only immutable linear inputs are CPU-mapped. On the same Radeon, twelve runs each exercised all five shared layouts through four producer/consumer iterations per layout. All 240 frames passed readback, with 240 acquire FDs and 180 release FDs passed back to the writer. The final release for each layout was awaited by the verifier. This remains a same-GPU check.

The private Wayland fixture now sends the linear XRGB and ARGB controls plus the available non-linear ARGB buffers. A producer writes the tiled images and waits before the client sends them. The receiver checks every modifier, offset and stride, detaches the surfaces and samples the retained attachments on a render worker. Twelve runs on the Radeon each checked six buffers, including one two-plane allocation. All 72 attachments were released once after retirement and none before. The fixture does not publish those layouts to desktop clients.

### ADR 009 — Connect a committed Wayland timeline to a Vulkan draw

`tools/check-vulkan.sh --dmabuf /dev/dri/renderD128 --timeline` exercises a private client and compositor with separate file descriptions for the same render node. The compositor blocks an unsignaled acquire before publishing the attachment. After the client signals it and detaches the surface, a render worker exports the retained attachment's acquire point as a sync_file, imports it into the Vulkan queue and samples the PRIME image. The worker records the completion fence with Smithay before dropping the attachment, not after waiting for readback. A failure to export the acquire is an error. If submission or release export fails, the verifier keeps the attachment until the submission slots retire.

On RADV NAVI10, sixteen runs passed. Each verified the release timeline stayed at zero through detachment, handed a real sync_file back to the release tracker and observed the requested release point of two after pixel verification. The full Radeon check, the standalone Lavapipe composition checks and both nested bridges passed under validation. The dedicated client uses one linear ARGB image with a CPU-signaled acquire. This does not measure overlap, prove the release was still pending at handoff, or enable direct Vulkan client composition in the live shell.

### ADR 010 — Sample an eligible fullscreen client directly into nested WSI

The opt-in sampled presenter now reuses the dispatch-side fullscreen coverage checks. It accepts only one opaque XRGB8888 layer with an explicit acquire, one zero-offset linear plane, normal orientation and a one-to-one raster exactly matching the output. No visible child overlay, popup, shell layer, OSD, capture, magnification, color adjustment or active transition can be present. Ineligible scenes still take the retained GLES path. The new route is called `vulkan-fullscreen-client` in the frame trace, not scanout: it executes a textured Vulkan draw.

The worker imports the client's acquire sync_file separately from the WSI acquire semaphore. It samples the normal top-down client rather than flipping it like the GL stage. The worker holds the captured attachment and descriptor until the command fence retires. No scanout feedback or new Wayland formats are advertised. Every client draw repairs the entire image. Resuming composition invalidates the retained stage and repairs the full output; a lock update cannot skip a previously active client.

On RADV NAVI10 the [fullscreen pixel fixture](RUNNING.md#vulkan-composition-check) verified all 1,024,000 RGB pixels of a real Wayland PRIME gradient, then a different SHM gradient on the same fullscreen surface. GLES, blit and sampled presentation each passed. The test checks the sampled-route diagnostic so GLES fallback alone cannot count as success. After the replacement, all 42 host-visible client-tree comparisons with GLES matched exactly in one run. In a repeat spanning a clock change, 13 matched exactly and 29 differed only within the panel clock area. The 27 isolated sync and lock tests passed, including overlay rejection and lock-layer clears. These are nested correctness tests, not latency measurements, native KMS or general Vulkan desktop composition.

The same command runs a fullscreen churn client. Each frame uses a fresh GPU allocation and explicit timeline point. Every third frame uses a half-resolution source with a viewport, which must return to GLES. The verifier checks each host image and the route recorded in the frame trace. One client disconnects while its fourth buffer is still attached. A second client completes 36 frames and checks each preceding release and its final release.

Two validation runs on RADV NAVI10 checked 80 frames in total: 54 direct Vulkan client draws and 26 scaled GLES fallbacks. Both fresh clients completed all 36 releases in order. The isolated compositor held 74 open descriptors at every post-warm-up sample in each run. This is a short descriptor-growth check, not proof of unbounded leak-free operation or a VRAM measurement. The host mode stayed at 1280×800; it was the client buffer dimensions that changed.

`tools/check-vulkan-nested.sh --client-scales --render-node /dev/dri/renderD128` keeps the host at 1280×800 and 100% but runs five independent sampled-presentation desktops from 100% through 200%. The client reads the actual preferred scale and fullscreen configure from Wayland. An independent check computes the logical extent, the rounded buffer dimensions and the expected presentation route.

On RADV NAVI10 all 200 solid-color frames matched every host-visible pixel and the expected route. Full-size images at 100%, 125% and 200% were exact one-to-one sources; the 150% and 175% rasters were 1281×801 and 1281×802 and correctly returned to GLES rather than stretching the overhang. In total, 81 frames used direct sampling and 119 used composition. All five replacement clients completed their 36 ordered release checks. This verifies routing and solid coverage, not subpixel filtering of patterned content.

### ADR 011 — Render to alternating PRIME output images without WSI

The shared sampled pass now distinguishes a Wayland swapchain from an external output. The former ends in `PRESENT_SRC_KHR`. The latter acquires foreign ownership, loads previous pixels only for a known age, paints the repair regions, and returns the image in general layout to the foreign owner. An exported sync_file must complete before mapping a result or updating the shared GLES stage. It does not replace the display's later page-flip retirement.

The [render-node check](RUNNING.md#vulkan-composition-check) cycles two independent 197×113 linear XRGB8888 allocations. For each usable ARGB8888 input layout it changes one region per frame and invalidates both output ages halfway through. Every visible RGB pixel, including pixels outside the repair, is compared with the CPU model. The X byte is padding. A layout unavailable to GBM/EGL is reported and skipped, but a Vulkan import, synchronization or pixel failure is fatal. At least one layout must complete.

On RADV NAVI10 all five shared stage layouts passed 24 frames each, including 20 partial repairs per layout. This is 120 render-node frames and 2,671,320 RGB pixel comparisons per run. The output images were not displayed. Separately, an isolated VKMS guest ran the existing GLES path with a 60/75 Hz mirrored pair (88 matched flip groups) and independent 1024×768 and 800×600 outputs. The guest's 71 direct, seven overlay and ten composed mirror flips do not establish native Vulkan presentation or physical display support.

### ADR 012 — Opt in to native KMS transfer per output

`--vulkan-kms-present` is distinct from both Wayland WSI modes. It still composes the desktop with GLES. The native presenter matches the selected **primary** node to Vulkan device metadata and allocates on that device's render node. It requires a hardware EGL stage, two explicit linear XRGB8888 targets, and successful ADDFB2 imports and TEST_ONLY commits for both slots on the selected connector group. It never relabels an implicit layout as linear. Unavailable targets fall back to the existing GLES transfer **before** activating the new slots. No mid-flight device-loss recovery or cross-GPU transfer is claimed.

The first target is cleared to black before a mode change can expose it. The compositor passes the Vulkan sync_file to every primary plane only if every member accepts IN_FENCE_FD, otherwise it waits for completion. The next GLES bind retires the stage's Vulkan reads independently. Output slot reuse remains gated on all replacing flips. Direct and overlay paths still take precedence and do not use the Vulkan copy.

The render-node diagnostic selects the physical device from its reported primary identity without opening that primary device. On RADV NAVI10 it verified the initial black image and 12 changing 163×127 handoffs through both completion policies. This checks the GPU half of the bridge, not DRM master, framebuffer acceptance, hardware page flips or real monitor behavior.

In the isolated two-output VKMS guest the opt-in correctly refused software EGL, selected GLES readback and completed 88 paired flips at 60/75 Hz. The primary/overlay workloads released their attachments. This is evidence of fallback, not of the Vulkan scanout route.

### ADR 013 — Upload a fullscreen SHM client directly to Vulkan

Nested sampled presentation now accepts a single opaque XRGB8888 SHM attachment with a full, unrotated, unscaled mapping and no visible child. It reuses the existing fullscreen and shell exclusions, including lock, capture and transition rules. The trace distinguishes `vulkan-fullscreen-shm` from the explicit PRIME route `vulkan-fullscreen-client`. ARGB, crop, rotation, oversized, overhanging and layered cases stay on GLES.

The worker copies each row under Smithay’s protected pool access. Offsets, padding, checked size arithmetic and the unused X byte are handled before WSI acquisition. A per-image cap of 32 MiB bounds the two staging slots and one sampled image. Allocation is lazy. The image survives successive uploads; returning to GLES drops the upload resources and forces full repair.

The [nested pixel fixture](RUNNING.md#vulkan-composition-check) checked a PRIME gradient, three XRGB gradients stored at offset 32 with 64 bytes of row padding and zero X bytes, then an ARGB replacement. On RADV NAVI10 each of GLES, Vulkan blit and sampled presentation matched all 5,120,000 RGB pixels per run. Frame traces required the expected route for every source, so a silent GLES fallback could not pass as direct sampling.

### ADR 014 — Clip fractional fullscreen raster overhang at 1:1

A fullscreen PRIME candidate now retains the precise output size used to prove coverage. Its image can include extra rows or columns produced by rounding the logical configure up. The Vulkan sampler uses the true image extent and clips the normalized UV endpoints to the visible physical size. A second output size cannot reuse the first output’s eligibility. Buffers that genuinely need scaling still take the compositor route.

The five-scale [nested fixture](RUNNING.md#vulkan-composition-check) now fills full-size frames with an X/Y gradient instead of a solid. Before and after the change, every pixel matched the same top-left 1280×800 reference across 200 frames on RADV NAVI10. The 1281×801 and 1281×802 images at 150% and 175% no longer need GLES just to trim the overhang. Direct Vulkan draws went from 81 to 135; the 65 half-size controls used GLES. All five fresh clients verified their 36 releases. This is a route and correctness comparison, not a performance result.

### ADR 015 — Composite bounded SHM subsurface trees from the captured scene

A fullscreen XRGB8888 SHM root may now have visible XRGB8888 or premultiplied ARGB8888 children. Eligibility is computed from the same immutable, front-to-back attachment snapshot as GLES. The traversal ignores off-output nodes, stops at the opaque root, and reverses the visible list for painting. Destinations use the same edge rounding as the native scanout proof. A crop, rotation, alpha modifier, incompatible format or non-1:1 mapping on any visible layer disqualifies the whole tree. Popups, effects, capture and lock still take the existing fallback path.

A 16-layer ceiling, device dimension checks and a 32 MiB combined pixel budget bound the per-output upload. Each slot has disjoint image ranges followed by one quad instance per layer. The worker rechecks all guarded SHM copies before acquiring WSI. It draws the root with replacement blending and the children with premultiplied source-over. The full destination rectangle is preserved when the output clips an edge. Movement can reuse the same allocation; a shape change retires the previous ring first. The trace labels this route `vulkan-fullscreen-shm-tree`.

The [nested fixture](RUNNING.md#vulkan-composition-check) fixes XDG geometry so a child crossing the left edge does not reposition the toplevel. It covers overlap, half-transparent pixels, stacking changes, clipping on both sides, children behind the root, rotation fallback, ARGB root fallback and return to direct upload. GLES, Vulkan blit and sampled presentation each matched all 11,264,000 RGB pixels in 11 states on RADV NAVI10. Both Vulkan routes also matched all 21 ordinary desktop reference frames. This is not native scanout or a performance comparison.

### ADR 016 — Map transformed SHM sources at unit texel scale

The snapshot exposes each retained buffer’s original raster, exact viewport source, transform and opacity. The worker budgets and uploads the original raster, then maps the destination edges to normalized source coordinates. All eight Wayland orientations and integer source crops can use direct sampling when the transformed source and physical destination have equal dimensions. The output scissor trims fractional-scale overhang **after** orientation. Fractional source coordinates, true resampling and non-opaque roots still use GLES.

On RADV NAVI10 the [nested client fixture](RUNNING.md#vulkan-composition-check) checked all orientations with non-square X/Y gradients, a 1280×800 viewport at (5, 9) in a 1293×815 raster, and a rescaled control. All three routes matched 21,504,000 RGB pixels apiece in 21 states. An initial run crossed a panel clock change in the separate ordinary desktop comparison; a repeat matched all 21 desktop frames exactly on both Vulkan routes. The five-scale run also checked four SHM rotations per desktop following the PRIME sequence: 220 frames and five sets of 36 ordered PRIME releases. The harness checks the trace as well as the host capture for every rendered state.

### ADR 017 — Repair fullscreen SHM scenes by presented footprint

The worker now remembers only surface and attachment identities, applied sampling geometry, opacity, format class and commit number from a successful frame. No previous client buffer or pool pointer is retained. A mapping or stacking change damages the old and new footprints. A stable mapping reuses Smithay’s aligned damage projection, including quarter turns, for commits still in its history. Lost history or a new attachment with no damage evidence invalidates the entire affected layer.

Each acquired image combines these changes with the output’s existing swapchain age history. Switching to desktop or PRIME, or rebuilding the output, discards the SHM baseline. Traces report actual changed and repaired output pixels rather than crediting every client draw as a full refresh. This step still uploads all source images.

The [nested fixture](RUNNING.md#vulkan-composition-check) added 14 child-only updates over a fixed gradient, including moves across and outside the output, two 12×8 patches on opposite sides of a 90° turn, and removal. RADV NAVI10 used partial swapchain repair on 11 of 14 updates; both patches contributed 96 changed pixels each. All 35,840,000 RGB pixels per path matched across the 35-state run. Buffer ages depend on the host and a full repair is valid when history is unavailable.

### ADR 018 — Retain unchanged SHM texels and measure the copies

Layer identity, attachment identity, raw dimensions, format class and damage generation must agree before skipping an upload. Changing only position, source transform or opacity updates the quad, not the image. Only a successfully presented resident texture is eligible. The opaque root may survive a ring rebuild caused by changing child count. Other textures retire before replacement. No client attachment is retained for this cache.

On the same 14 child-only updates in the [nested fixture](RUNNING.md#vulkan-composition-check), the new frame counters recorded **26 uploads / 57,933,824 bytes** before reuse and **4 uploads / 196,608 bytes** after. Both post-change runs retained 11 partial output repairs and matched all 35,840,000 RGB pixels per backend. Pure moves, child removal and rotation uploaded no new pixels. The two patch commits still copied the complete 128×96 child. These are staged pixel bytes, not frame time or GPU bandwidth; the [profiling guide](../tools/profiling/README.md) explains the counters.

### ADR 019 — Upload only damaged source texels

A resident surface can reuse its previous raster across buffer replacements when its dimensions and format class match and the snapshot still contains the required damage history. The union of buffer-space damage determines the source copy. This is separate from the clipped, rotated destination damage used for output repair. The worker packs the checked rectangle under SHM pool protection and copies it to the corresponding image offset. A partial write preserves the previous shader-readable image layout; a complete rewrite can discard it. Missing history, a different surface or an incompatible allocation requires a full upload.

In two nested runs of the same 14 child-only changes on RADV NAVI10, staging fell from 196,608 to **99,072 bytes**: two new 128×96 images and two 12×8 patches at four bytes per pixel. The rotated and unrotated patches each transferred 384 bytes. All three paths matched the 35-state fullscreen oracle and the sampled route used 11 partial output repairs. With validation active, offscreen pixels passed on RADV and lavapipe; the Radeon render-node timeline, external output and five sampled bridge layouts also passed. These tests do not perform physical modesetting.

### ADR 020 — Cull fully covered SHM children from the same captured scene

The SHM tree now uses the desktop’s bounded coverage proof. Only unattenuated XRGB children provide opaque rectangles. A single visible pixel keeps an underlying surface eligible, and ARGB never counts as proof of coverage. The fullscreen root remains the replacement pass. When coverage changes the upload layout, a matching texture can follow its surface rather than its old draw index. Client attachment lifetime remains independent of texture reuse.

The [nested fixture](RUNNING.md#vulkan-composition-check) now changes a covered tile, reveals it through a one-pixel gap, restacks it, clips it at the output edge and shows it through a translucent cover. Across those seven stacked states, source uploads fell from 12 / 393,216 bytes to 7 / 221,184 bytes in two runs. Conservative changed-output accounting rose from 80,064 to 86,208 pixels as the visible list changed. This is not a claim of lower total frame time. Each renderer matched the 43-state fullscreen reference (44,032,000 RGB pixels); separate desktop comparison differences were confined to the panel clock.

### ADR 021 — Bound repairs by visible footprints, not draw indices

Match layers by surface and mapping when a sibling is culled or restacked. Subtract fully opaque foreground coverage separately in the old and new scenes. If two surviving layers swap order, only their visible overlap changes. A mapping change still repairs both footprints. This is output damage, not an instruction to discard source texels that a later frame could expose.

The same seven overlap states in ADR 020 now mark 67,776 changed pixels, down from 86,208, retaining 7 uploads / 221,184 bytes. Two nested runs matched 44,032,000 fullscreen RGB pixels per path. The fixture caps damage for a one-pixel reveal, a restack and a translucent reveal; a deterministic unit oracle also checks that every changed contributor is covered across 96 small scenes. These are fixture counts, not frame-time measurements.

### ADR 022 — Keep named cursors on the nested host

The nested display advertises the Wayland cursor shape protocol. Smithay checks the focused client and pointer serial. Strata applies named and hidden requests to the Winit window, not the desktop raster, so a shape change alone needs no new client frame. Reset the image when the focused surface or cursor disappears, the pointer leaves a client, or the session locks. The native backend does not advertise this extension: it has no native input seat yet.

A private-socket test binds a real pointer and shape device, exercises stale and valid serials, switches between text, hidden and custom requests, destroys each surface and attempts a request after leaving. A two-output lock test verifies that a hidden cursor cannot persist into the lock. This establishes protocol state, not cursor pixels. Custom surface requests currently fall back to the default icon.

### ADR 023 — Forward cursor images independently of desktop frames

Nested clients can supply a single ARGB8888 or XRGB8888 SHM cursor. Validate and copy the applied attachment through the same guarded row packer as Vulkan. Convert premultiplied channels for Winit, sample the viewport in transformed buffer coordinates and scale the hotspot to physical pixels. Cap the source and target at 256 pixels per edge. An unmapped cursor hides the pointer; unsupported formats, child trees or out-of-bounds hotspots use the default icon.

A one-entry mailbox hands the last requested image to Winit's next event pump. Resetting focus, taking the lock or selecting another image supersedes that generation. Only a matching successful handoff can enqueue its captured frame-callback boundary on the output clock. Avoid calling Winit's visibility setter when visibility is unchanged: it reapplies the image and had produced 31 host cursor requests for 16 updates.

The [cursor fixture](RUNNING.md#vulkan-composition-check) checks 16 alternating images for each combination of three presenters and five scales. It compares the selected cursor's submitted SHM pixels and hotspot at the private host, plus the wire request count and client frame callbacks. Across 15 combinations that is 240 cursor updates, 437,760 ARGB pixels and 240 matching callbacks without further window commits. The probe observes host attachments during commit instead of requesting a later GL readback. These are not screenshots, hardware cursor-plane tests, or physical presentation times.

### ADR 024 — Accept explicit tiled XRGB client layouts on the sampled path

The previous fullscreen filter required one linear plane, even if the selected device could sample the actual client layout. Keep the coverage, zero origin, XRGB8888 and explicit-fence rules, but let the Vulkan importer check modifier sampling support, plane count, pitches, offsets, shared allocation identity, memory compatibility and importability. Unknown, implicit and disjoint layouts stay on the existing fallback. This changes no Wayland format advertisement and does not enable native scanout.

In the [modifier churn fixture](RUNNING.md#vulkan-composition-check), the prior implementation produced the right pixels but fell back at the first one-to-one tiled frame (step 4). On RADV NAVI10 the new path exercised the advertised linear layout and four tiled layouts, including a two-plane layout sharing one allocation. Across five scales, 135 of 200 fresh PRIME frames sampled directly and all 65 intentionally resized frames composed. The verifier checked the RGB result and route on each frame, including 20 additional SHM rotations, and observed 36 ordered releases per completed run. Descriptor counts ranged from 74 to 76 after warm-up on this fixture. This is not a general leak or performance guarantee.

### ADR 025 — Sample an explicit PRIME root and SHM overlays together

The mixed fixture initially rendered the correct pixels through GLES even when the root and overlays were all eligible. Capture the opaque, one-to-one, upright PRIME root from the same applied tree as its visible SHM children. Import its acquire fence and layout using the standalone path and record the external ownership transfer and any child uploads in one submission. The first SHM layer can now be translucent when the root is PRIME. Preserve the source textures when equal-sized siblings swap stacking order, but repaint the output for a fresh PRIME frame. Keep the original scene available for fallback; this does not add native scanout eligibility.

Two independent nested runs on RADV NAVI10 each checked 200 fresh PRIME frames plus 20 SHM rotations at 100–200% scale, including the five layouts from ADR 024. Each run took the mixed Vulkan route 135 times and composed the 65 intentionally scaled controls. The verifier checked the resulting RGB values, stacking order, absence of repeat uploads on movement-only frames, disconnect and replacement, and 36 ordered release points per completed scale. Open descriptors ranged from 76 to 78 after warm-up. This measures the fixture, not long-running desktop memory use.

### ADR 026 — Stress changes of Wayland swapchain extent

Same-size replacement only proves retention of the existing stage. In the opt-in [bridge check](RUNNING.md#vulkan-composition-check), resize the actual private Winit surface through 397×257, 257×397, 641×243 and its initial extent six times. This covers equal-byte-count changes in row pitch, growth, shrinkage and restoration. Reject an ignored request; the usual compositor host does not own a test event loop and cannot enter this path. Change the base color at every extent, include a lower-right-edge update, verify all pixels after each submit, and require partial repairs at each size. Count only the test process’s open file descriptors and reject continuously rising cycle minima after warm-up.

Two independent RADV NAVI10 validation runs each exercised 24 size changes on each presenter. Including the ordinary layout checks, each run verified 300 blit and 348 sampled frames, with 100 and 116 partial repairs respectively. Both presenters measured 34 open descriptors at every post-warm-up sample. The repeated run also completed the real SHM and DRM timeline client checks. These are nested WSI results, not physical modesets or a proof that all resource leaks are absent.

### ADR 027 — Preserve PRIME surface damage independently of its allocations

The small-update fixture exposed a full 1,024,000-pixel damage report for a 37×29 patch in the next allocation. Use one captured surface tree for all nested sampled clients, not a KMS plane candidate for PRIME and a different tree for SHM. Keep the output extent that proved coverage, a committed damage snapshot for the root and each overlay, and only identity/geometry stamps after successful presentation. The imported image still has its own acquire wait on every submission. Only staged layers have reusable upload textures; discard the ring when the last SHM child disappears. Desktop transitions, unknown history and output replacement remain conservative. Native plane selection is unchanged.

The [small-update check](RUNNING.md#vulkan-composition-check) observed exactly 1,073 changed pixels on the plain PRIME updates. The mixed variant also accounted for moving and restacking children. Each variant checked 200 fresh synchronized PRIME frames and 20 SHM rotations across five scales and five explicit layouts on RADV NAVI10. In both variants, 160 of 175 post-initial updates in completed runs used a partial swapchain repair. The rest received full repairs where required by image history. RGB checks include the last visible row and column. This is a damage-area measurement, not a speedup claim.

### ADR 028 — Convert viewport crops back to raw buffer coordinates

An asymmetric crop on a padded, quarter-turned buffer exposed the wrong top-left pixel: (149, 12, 31) instead of (149, 11, 34). The Wayland viewporter protocol specifies the source after buffer transform and scale, but both captured and live sources applied the rectangle transform in the other direction. Use one inverse rectangle mapping for both. Apply that same direction to surface-local damage when converting it back to buffer damage. The raw-buffer damage API is unchanged.

The private Wayland test `asymmetric_viewport_crops_and_surface_damage_follow_all_transforms` checks both source rectangles against independently calculated raw coordinates for all eight transforms and checks a surface-local update following each crop. The renderer continues to use the full image for uncropped viewports.

### ADR 029 — Reuse the sampled layer transform for PRIME roots

The original PRIME filter fell back to desktop composition at the first integer crop. Use the same source mapping and oriented destination proof as the SHM path, including rotation, reflection and fractional-output clipping. A quarter-turned image can be narrower than the output, so validate the mapped destination rather than comparing raw widths. Continue to require an opaque XRGB layout and an explicit wait; actual rescaling and fractional sources remain composed.

The [viewport fixture](RUNNING.md#vulkan-composition-check) varied five XRGB layouts, all eight buffer transforms, an asymmetric crop and five output scales on RADV NAVI10. With and without SHM overlays it sampled 135 one-to-one PRIME frames and composed 65 intentionally rescaled controls per variant. All RGB checks, release ordering and SHM rotations passed. A separate 100% run checked the fixture against GLES, blit and sampled output. Both Vulkan presenters also matched all 21 ordinary desktop captures exactly in that run.

### ADR 030 — Choose the Vulkan format for each imported sampled image

An explicitly advertised XBGR8888 client initially fell back at the first frame. Select BGRA8 for XRGB/ARGB and RGBA8 for sampled XBGR. Query that exact format’s modifier features, plane count and importability, and create both the image and view with it. Force alpha to one for the X lane. Reject XBGR for bridge transfers and output targets, which still require their existing BGRA contracts. Do not change the advertised Wayland formats or the scanout pipeline.

On RADV NAVI10 the [XBGR fixture](RUNNING.md#vulkan-composition-check) zeroed the X byte and swapped the stored red and blue bytes without changing the RGB oracle. At five scales and five explicit layouts, 135 frames sampled and 65 deliberately scaled frames composed. A second run with moving SHM overlays checked 200 fresh XBGR buffers and 160 partial repairs over 175 post-initial updates in completed runs. The asymmetric crop fixture also matched GLES, blit and sampled output at 100%. The existing Radeon and software Vulkan validation checks passed.

### Native virtual-display checkpoint — disconnect and reconnect

A diskless, networkless two-controller VKMS guest used 1024×768 modes at 60 and 75 Hz. In both mirrored and extended layouts the opt-in Vulkan KMS request correctly selected software GLES fallback. The test toggled the secondary virtual connector’s configfs status through four disconnect/reconnect cycles per layout, waited for each status change, checked the status returned to its starting value at every reconnect, and required SHM client frame callbacks before, during and after the outage. In extended mode the primary status file stayed untouched. Both sessions removed their status files on exit. This exercised 16 virtual transitions and six callbacks, not a physical connector or hardware Vulkan scanout. It covered the connector-status portion of [the hotplug fixture](../tools/profiling/vkms-hotplug.py), not its separate GTK controls test.

### ADR 031 — Preserve each producer’s synchronization in mixed surface trees

A separately synchronized ARGB child initially forced the whole tree through GLES. Capture one ordered list of visible layers, retaining full mapping and committed damage for each. Import each eligible PRIME attachment with its own explicit acquire point and wait on all those points in the graphics submission, separately from WSI acquisition. Return ownership of every imported source after sampling. The waits, source textures and attachment references survive through command completion. The per-output semaphore pool grows only to the bounded layer count, and only SHM layers consume the upload budget. If two attachments refer to the same backing allocation, do not attempt to acquire that allocation twice: compose the original tree on GLES.

On RADV NAVI10 the [synchronized child fixture](RUNNING.md#vulkan-composition-check) verified all of the following at five scales, including a mapped disconnect and replacement:

- An opaque PRIME root, moving SHM child and translucent PRIME child sampled 135 times and correctly composed 65 rescaled controls.
- A fresh XBGR root and two PRIME children sampled 200 times with no child staging. Of 175 post-initial updates in completed runs, 160 used partial repairs.
- Distinct child buffers aliasing a single allocation composed all 200 frames on GLES and matched the RGB oracle. The non-aliased transformed fixture also matched the GLES and blit references at 100%.

The child fixture delayed each child’s first acquire, required its release point to stay pending while mapped, and checked retirement after removal. It does not establish hardware overlay support or represent a frame-rate benchmark.

### ADR 032 — Treat a committed alpha multiplier as composition state

Expose `wp_alpha_modifier_v1` to Wayland clients. A change to the applied multiplier invalidates the affected composition, not the client texture. A repeated multiplier does not request another redraw. GLES, Vulkan, cursor conversion and native plane admission read the same committed value. Only `UINT32_MAX` proves full opacity, even when a smaller integer would round up to one in single precision. A translucent root uses composition. On a lock frame this means rendering over opaque black, never over the previous desktop.

The private protocol fixture caught an early reset: committing the parent after destroying a synchronized child’s modifier applied the reset before the child committed. Merge the child’s already-cached transaction into the parent and preserve ordering against outstanding blockers. Do not manufacture a child commit. The regression covers pending multiplier changes, destruction, an uncommitted detach, redraw requests, the retained snapshot and the unchanged texture generation.

On NAVI10 the [opacity fixture](RUNNING.md#vulkan-composition-check) checked XRGB transparency and restoration plus half and restored premultiplied ARGB, with no damage, callback or new attachment. Using an ARGB source with channel and alpha bytes of 128 gives exact halves of 64 without depending on how a driver rounds 127.5. The SHM overlays matched the RGB oracle on GLES and both Vulkan presenters. Two PRIME children and an XBGR root matched 40 additional opacity-only captures across five scales with no staging. The five runs also verified all 200 ordinary PRIME frames and 175 partial repairs in the steady sequences. A separate offscreen GLES lock test replaced a green sentinel with black under a fully transparent XRGB surface. The private Weston cursor fixture checked 240 images, including 45 multiplier-only transitions across all three presenters and five scales. These are not physical scanout tests.

### ADR 033 — Filter in raw client space and damage the sampled footprint

Preserve fractional viewport edges in the immutable scene. Aligned, one-to-one quads still use nearest sampling and exact integer damage. Other quads require linear filtering on the actual optimal-tiled SHM image format or the selected PRIME modifier. An unsupported combination returns the original scene to GLES before swapchain acquisition. A fresh PRIME import starts with the requested sampler. A retained SHM texture can change sampler after the previous slot fence completes without replacing the image. Do not apply these relaxed criteria to hardware plane admission.

For a filtered edit, expand raw damage by one source texel **before** intersecting it with the crop, transform both corners, project onto the physical destination and round outward. The upload region still covers only changed raw texels. The [viewport fixture](RUNNING.md#vulkan-composition-check) modifies a column just outside the crop: that edit visibly changes one output column. The sampled presenter correctly uploaded 32 bytes and marked a conservative 42-pixel repair footprint. Four local edits together uploaded 460 bytes; five viewport/transform-only changes required no upload. The ten states matched exact RGB on GLES, blit and sampled hosts, and at all five sampled scales.

The gradient run on RADV NAVI10 sampled 200 of 200 PRIME frames with two synchronized children at 100–200%, including actual magnification, reduction, asymmetric fractional crops and all eight orientations. The initial cross-layout test requested a 1608×2566 rotated XBGR buffer. GBM refused that allocation twice on the two-plane modifier before a renderer could see it. A linear-only control of the same dimensions passed. The cross-layout fixture now reduces both axes at 0/180° and only the vertical axis at 90/270°. It still requests every advertised layout and fails rather than substituting another modifier. This is not evidence for the refused extent or physical scanout.

### ADR 034 — Try a native client draw only after hardware planes

Keep hardware direct scanout and overlay tests first. Only the opt-in Vulkan output can then draw an eligible fullscreen tree into a shared image. A still-active direct plane first retires through the existing composition path. The worker cannot look ahead into a shared slot that may still be displayed. It waits on each committed producer, completes the Vulkan submission and foreign ownership release, then submits the ready image to KMS. This conservative path needs no KMS input fence; it is not an asynchronous performance claim. Publish texture stamps and advance the rotating pair only after every mirrored controller has completed the flip. Rebuild the desktop and invalidate client history on exit, including lock and blank frames.

Nested WSI and native shared images use the same client import, upload and damage code. Each command slot owns the producer semaphores it recycles, independent of the WSI acquisition semaphore. The [render-node fixture](RUNNING.md#vulkan-composition-check) captures actual Wayland commits with a DRM timeline, detaches the root and child, and samples the held scenes on a worker before releasing the attachment. It compares every output pixel against a CPU reference, including an alpha-blended moving child clipped at the boundaries and a full black stage inserted between two client frames.

On NAVI10, 16 consecutive validated runs each checked 17 client frames (13 partial repairs) plus the black frame. The 17×11 SHM child required two uploads totaling 1,496 bytes, one on first use and one after the stage invalidated the cache. The five-scale nested tests still sampled all 200 filtered PRIME frames, and all 200 deliberately aliased frames used the safe fallback. The separate 60/75 Hz dual-VKMS fallback check recorded 88 paired flips (71 direct, seven overlay and ten software readbacks) with no missing secondary event. The guest lacks a hardware Vulkan stage. None of these readings verifies a physical KMS flip. A dedicated card is still needed to observe the `vulkan-client` transfer with real atomic commits.

### ADR 035 — Retire the shell’s profile watcher along with its output fixtures

Repeatedly launching a fresh process did not reveal a descriptor retained by every short-lived shell. In a single test process, the two private Wayland sessions per cycle grew from 22 to 48 descriptors after two warm-ups. The growth was two eventfds per cycle. An idle shell and the power-profile watcher alone reproduced it; constructing and dropping the event loop, display or config listener separately did not.

The existing Quick Settings worker now opens the system bus off the dispatch thread. Only a delivered connection creates the watch and subscribes on its private GLib context. If a shell disappears before polling, there is no pending bus callback keeping that context alive. The [private bus test](RUNNING.md#vulkan-composition-check) drives a name change and 16 profile invalidations. All 16 watcher teardowns returned to eight open descriptors on this host. The same in-process Radeon stress test then stayed at 15 after warm-up. These are local observations, not a requirement for other drivers to use the same descriptor count.

### ADR 036 — Check final-reader release and independent output damage together

Capture each synchronized commit twice, at 100% and 150%. Two workers each own a separate Vulkan device, pair of output images, damage history and SHM cache on the same physical Radeon. The second takes every other snapshot. It holds the last frame until the first worker has retired, verifies that the release timeline is still at zero, and only then renders. The client requires the release to reach point two after the final snapshot retires.

Each validated run compared 17 full-rate and nine reduced-cadence client frames against CPU references. The 100% worker had 13 partial repairs and two uploads (1,496 bytes) around the black interlude. The 150% worker had seven partial repairs and one 748-byte upload; the other worker’s invalidation did not evict it. The oracle permits one byte of rounding for filtered pixels and another for blended pixels. This checks shared attachments and independent draw histories, not physical mixed-refresh timing or a second GPU.

### ADR 037 — Keep XDG menus in the composited client stack

Use the same immutable popup-first snapshots and rounded window geometry as the GLES renderer. Translate each local rectangle by its tree’s physical origin before testing visibility, including subsurfaces that extend past their parent. Every popup and the root share the existing layer and upload budgets. This does not make a menu eligible for a single scanout plane.

The [fullscreen check](RUNNING.md#vulkan-composition-check) adds nine menu frames to the previous 43. At 1280×800 each of the three presenters matched 53,248,000 reference pixels. The menu, button, translucent nested menu and clipped menu each uploaded once on the sampled path. Moving the button, removing each role before its surface was destroyed, and revealing the parent required no new upload. The menu crossing the bottom-right corner damaged just 100 visible pixels on entry and exit. These are nested compositor results.

### ADR 038 — Accept fully covered ARGB roots without guessing from their pixels

Keep the applied opaque regions in the same immutable snapshot as the viewport, alpha and buffer. A single full region or a bounded union covering every logical pixel allows an ARGB root on the replacement pass. Missing coverage, any opacity attenuation, or filtering that can reach outside a crop preserves GLES composition. Hardware plane rules are unchanged.

In the [fullscreen fixture](RUNNING.md#vulkan-composition-check), 59 images matched 60,416,000 pixels per presenter at 1280×800. Splitting the region into halves or restoring one removed pixel took the sampled path. Leaving out that pixel, clearing the region or setting the multiplier one below its maximum did not. With `STRATA_TEST_ARGB=1 STRATA_TEST_MODIFIERS=1 STRATA_TEST_PRIME_DAMAGE=1 STRATA_TEST_PRIME_CHILDREN=2`, all 200 PRIME frames were sampled across five scales, including four modifier layouts beyond linear and a two-plane layout. The 36 synchronized allocations per scale retired in order. These checks used the Radeon render node under a private nested compositor, not a physical output.

### ADR 039 — Prefer client layouts actually importable by both renderers

An opt-in sampled presenter may put a preferred **sampling**, never scanout, tranche ahead of the GLES list on the main render node. Require explicit synchronization and matching EGL and Vulkan nodes. On the render worker before publication, try up to eight explicit layouts each for XRGB, ARGB and XBGR. Require an actual GBM allocation, unchanged modifier, successful Vulkan memory binding with linear sampling support, and a GLES texture import. A 256×256 probe does not promise that an arbitrary extent, multi-allocation buffer or client fence will work. Per-buffer validation and the fallback path remain required.

Keep every original EGL pair available to older clients. The [nested client](RUNNING.md#vulkan-composition-check) compared v3 modifier events against the format-table FD, main and target devices, tranche flags, uniqueness and complete pair list of both default and per-surface feedback for v4, v5 and v6. On RADV NAVI10, the sampled presenter preferred 15 of 325 pairs. GLES and blit kept all 325 together. Rotating through XBGR modifiers, all 40 frames used the expected route on each presenter and all 36 release points were observed.

### ADR 040 — Keep single-pixel Wayland colors as solid draws

Advertise `wp_single_pixel_buffer_manager_v1`. Capture its premultiplied RGBA channels and the committed viewport with the rest of the immutable scene. Use the existing instanced solid pipeline at the right position among texture draws, without creating a SHM copy or a per-client GPU texture. Check the original integer alpha before allowing a fullscreen replacement or skipping a black lock backdrop. A value one below the protocol maximum rounds to one in single precision.

The [nested check](RUNNING.md#vulkan-composition-check) now compares 72 states on each presenter, or 73,728,000 pixels per presenter at 1280×800. The 13 color states also passed at five scales from 100% to 200%. The only upload within those states was the actual 32×18 SHM sibling, once for 2,304 bytes. Moving, fading, restacking and removing the solid layers required none. The offscreen lock fixture started from a green buffer and checked every repaired pixel over black with full, nearly full and half-alpha protocol colors, including changes to the surface multiplier. These checks did not lock or modify the host desktop.

### ADR 041 — Reproduce the fullscreen clear below translucent clients

The GLES desktop omits its wallpaper when a fullscreen window cuts off the stack. For that exact case, and only if the fullscreen window is the sole projected window without overview or a folder backdrop, use a black solid as the first Vulkan draw. Keep any visible lower subsurfaces, then blend the root and remaining surfaces in order. A proven opaque root still replaces the scene and skips lower siblings. A destination with an unknown backdrop still declines composition. An extra vertex record accommodates black without increasing the 16-attachment limit.

The [nested fixture](RUNNING.md#vulkan-composition-check) compared 86 images or 88,064,000 RGB pixels per presenter. The transparent root revealed a moving sibling; at the output corner, raising it above the root and removing it each changed only 110 pixels at 100% and caused no uploads. A root plus 16 visible children fell back to GLES. Removing one child restored Vulkan with all 16 remaining attachments and the black backing. The full-color, blended and recovery sequence passed at five scales. None of these changes relaxes scanout eligibility or session-lock clearing.

### ADR 042 — Check three synchronized layers with a translucent PRIME root

The [churn client](RUNNING.md#vulkan-composition-check) can now put a moving, independently synchronized DMA-BUF below a half-alpha ARGB gradient and another above it. Every fourth allocation raises the lower layer above both others. The producer writes the premultiplied bytes before signaling the acquire point. The reference quantizes the gradient independently before adding the revealed lower color and blending the upper layer.

With `STRATA_TEST_ARGB=blend STRATA_TEST_PRIME_CHILDREN=2 STRATA_TEST_MODIFIERS=1 STRATA_TEST_PRIME_DAMAGE=1 STRATA_TEST_OPACITY=1`, the nested Radeon run matched 200 client submissions at five scales, plus the multiplier-only changes and SHM rotations. All 175 post-initial patch repairs were partial. Each full client observed all 36 release points, after a prior client intentionally disconnected while mapped. This exercises per-layer ordering, not physical scanout.

### ADR 043 — Sample premultiplied ABGR clients without broadening output formats

The Radeon client's ABGR surface originally took the GLES path on the first frame, despite the equivalent XBGR layout working. Retain an ABGR DMA-BUF for sampling as RGBA8. Preserve its alpha in both the coverage proof and the image view, using Smithay’s format metadata. Transfer and color targets still reject both red-first layouts. The scene and the bounded feedback probe share the same four eligible client formats. The fixture now keeps one v3 pair set for both cross-version checks and allocation.

In the [three-layer case](RUNNING.md#vulkan-composition-check) from ADR 042, add `STRATA_TEST_XBGR=1` to supply premultiplied bytes in red-first order. The sampled renderer matched 200 submissions over five scales, including one- and two-plane layouts. All 175 post-initial repairs were partial. The first sampling tranche grew from 15 to 20 verified pairs on this render node. The union remained 325 pairs for v3 through v6, matching the default GLES and blit presenters. No new format is advertised for direct scanout.

### ADR 044 — Keep XDG window geometry separate from the fullscreen output

Before this change, a smaller fullscreen client took the GLES fallback on its first centered frame. Translate all trees by the same separately rounded window origin used by GLES. A smaller root requires a known black clear. Retain only the visible lower surfaces outside its opaque coverage. An oversized root can replace the clear only if it covers both far edges as well as the near ones. The draw guard checks signed offsets plus extent without wrapping. A crop never changes the texture coordinates of the remaining pixels. These rules do not change KMS plane eligibility.

The [geometry fixture](RUNNING.md#vulkan-composition-check) compares twelve states after the 86 previous reference images. On RADV NAVI10, GLES, blit and sampled presentation matched 100,352,000 RGB pixels each at 1280×800. Revealing the half-covered 32×18 tile changed 288 pixels. Hiding the tile, raising it and moving only the XDG geometry each needed no SHM reupload. The same twelve states also ran at five scales; at 175%, the upper-left pixel of the oversized gradient sampled the original texel (19,12), then (5,4) after a geometry-only move.

### ADR 045 — Confirm nested Vulkan lock presentation, not just GPU completion

In a private Weston 15 session on RADV NAVI10, a fullscreen client remained visible on the host after `ext_session_lock_v1.locked`. Both opt-in Vulkan presenters had submitted a full black frame. The session was otherwise idle, and the previous gradient persisted through the five-second capture timeout. A test-only Mesa MAILBOX override removed the stall. This does not establish its cause or guarantee that a queued frame was displayed.

Prefer MAILBOX when the live Wayland surface offers it, otherwise retain FIFO. For a full lock update, tag the presentation with a monotonic [present ID](https://docs.vulkan.org/refpages/latest/refpages/source/VkPresentIdKHR.html) and use [vkWaitForPresentKHR](https://docs.vulkan.org/refpages/latest/refpages/source/vkWaitForPresentKHR.html) with a two-second timeout. A failure propagates to the worker instead of confirming the output. Ordinary frames and incremental locker edits do not pay this wait. Both live Vulkan modes require the extension features at startup. Keep standalone FIFO checks, GLES, and native page flips separate.

The [private lock check](RUNNING.md#vulkan-composition-check) exercised a client disconnect and a full churn run on GLES and blit at 100% and sampled at five scales. Repeat with a premultiplied ABGR root, one PRIME and one SHM child, explicit modifier rotation, and small patches. Across both runs, 28 cycles checked 224 protected images, including the first host capture after Vulkan confirmation. Pending application frame callbacks and current releases stayed paused under lock. Resuming the sampled path required a full first repair and fresh child upload before partial repairs resumed. A separate forced-FIFO negative test reproduced the stall and got no locker confirmation. These are nested observations, not evidence about physical scanout or protection of the host session.

### ADR 046 — Exercise capture across a protected transition

A host screenshot verifies visible pixels but not the shell’s own readback. In the same private fixture, send a screenshot shortcut while the translucent locker is mapped. Require the synthetic profile's Pictures directory to remain unchanged through unlock. Repeat the shortcut after the pending client resumes. Check the internal PNG dimensions, opacity and every RGB value against the client pattern, not against the host screenshot. Require a full desktop submission for capture, then a fresh sampled scene with a full repair. The first resumed mixed scene rebuilds its SHM texture exactly once before ordinary movement can reuse it.

On the Radeon render node both configurations in ADR 045 passed all 28 blocked shortcuts and all 28 resumed PNG comparisons (28,672,000 pixels). Across the five sampled scales the small-patch run had 106 partial swapchain repairs out of 165 updates outside the two transitions. This checks synthetic keyboard dispatch and file output only; it does not test screencasting or the desktop portal.

### ADR 047 — Retain logical panel commands, not a second row buffer

The [Zed manifest](https://github.com/zed-industries/zed/blob/71c3c746abc944c0f6d4913f30475d51dc117f20/Cargo.toml) at the inspected revision points at a separate GPUI 0.3.0 source tree. The relevant references are the [entity storage](https://github.com/zed-industries/gpui/blob/ae352876787d0f3ec39592b7ba8fc6186eb4700e/crates/gpui/src/app/entity_map.rs), [observation context](https://github.com/zed-industries/gpui/blob/ae352876787d0f3ec39592b7ba8fc6186eb4700e/crates/gpui/src/app/context.rs), [subscription lifetime](https://github.com/zed-industries/gpui/blob/ae352876787d0f3ec39592b7ba8fc6186eb4700e/crates/gpui/src/subscription.rs) and [element phases](https://github.com/zed-industries/gpui/blob/ae352876787d0f3ec39592b7ba8fc6186eb4700e/crates/gpui/src/element.rs). Strata implements the patterns locally. No GPUI code, runtime, event loop or device is imported.

Keep the shell as the state owner. Typed UI-thread entities publish changes in layout, transform, paint and accessibility separately. An observer holds only a weak handle to one generation. Consumers pull changes when preparing a frame; repeated edits coalesce without callbacks or render-thread ownership. The panel keeps its measured clock, fitted label, workspace shapes and symbolic icon names separate. All remain logical; current scale, colors, assets, focus and hover are applied when replaying them. Locking retires the panel generation. Keyboard order, hover, pointer hit tests and accessible controls share the same visible, half-open ranges and stable panel keys.

The previous [panel pixel retention experiment](RENDER-PROFILE.md#reusing-panel-pixels-during-a-notification-replacement) regressed whole-frame medians. Leave that experiment opt-in. The default still draws into each new shell raster. The new `panel-prepaint` trace counts command-list builds and reuse, distinct from `panel-pixels` raster work.

With the optimized preview builds before and after this change, [notification replacement](../tools/profiling/README.md) on a private 1280×800 sampled desktop at 125% still produced twelve title submissions (2,496 damaged pixels total), no metadata-only frames and twelve height-change submissions (549,504 damaged pixels total). Both traces recorded 25 banner-time panel rasterizations. The new trace recorded one prepaint build and 26 reuses overall. These are work counts, not timing improvements. The inspector exercised keyboard focus and expansion with 50 queries on each of five surfaces and no submissions during the queries. Fourteen settled panel states including pointer hover, popovers, overview, layout chooser, keyboard traversal and return matched the preceding optimized build pixel for pixel on sampled Vulkan at 125% and GLES at 150%. Compare settled frames, not arbitrary animation timestamps. The session’s real accessibility bus was not used.

### ADR 048 — Distinguish a retained GLES target from the nested swapchain

An EGL window has a surface age, but the single GLES DMA-BUF read by the nested Vulkan bridge does not. Treating an unknown age as full damage repainted an entire output for every banner title change. Track whether this allocation still holds the last composition. Mark it current only after a successful stage presentation. A different extent, a new allocation or a client bypass makes it unusable. Same-size swapchain replacement preserves the old stage and its validity together. Continue tracking damage history separately on each Vulkan image; a small stage repair does not imply an equally small swapchain repair. A full lock update still replaces the whole output before confirmation.

Repeat the [notification replacement workload](../tools/profiling/README.md) from ADR 047 with `--vulkan-sampled-present`. Compare the optimized preview at 99f1dd3 against the new build, with the same 1280×800 headless Weston host at 125%. Twelve title edits repaired 2,496 pixels in total instead of 12,288,000. Twelve height edits repaired 549,504 instead of 12,288,000. Metadata-only renewals submitted nothing. Damage and upload counts did not change. These are areas in the intermediate GLES target, not frame-time or bandwidth measurements.

A separate run compared 14 full screenshots per configuration: the empty desktop, a synthetic notification, five title edits, six alternating height edits and dismissal. At 125% and 175% sampled and 150% blit, all 42 images matched the preceding build in the same clock minute. The [resize and lock checks](RUNNING.md#vulkan-composition-check) verified 48 resizes, 648 bridge images, 28 protected cycles and 28 resumed screenshots. Both lock fixtures require partial widget repairs on the retained target in each Vulkan mode. The ordinary rotating GLES window may need larger repairs.

### ADR 049 — Preserve momentum when reversing overview workspaces

[Rune’s spring](https://github.com/anomalyco/rune/blob/872eb4bf1b507776e8c535fab1cadff72a31632b/crates/rune-motion/src/spring.rs) and [layer state](https://github.com/anomalyco/rune/blob/872eb4bf1b507776e8c535fab1cadff72a31632b/crates/rune-motion/src/layer.rs) informed this change. Rather than depend on an unpublished workspace crate or start another clock, evaluate a critically damped, unit-mass spring on the output worker’s monotonic clock. The target is one page away. Angular frequency 48/s gives stiffness 2,304 and damping 96. Return the exact endpoint when both displacement and velocity are below their thresholds. A first pass at 36/s took 21–22 submissions for a single page on a 60 Hz nested host, up from 16. At 48/s the spring settles inside the previous 250 ms window.

An A → B → A reversal exchanges the two existing textures, reflects position and negates velocity in the new coordinate system. Changing direction no longer slides a screenshot of two half-visible pages past a third copy. A third destination still needs a composite snapshot; it can inherit compatible forward velocity but cannot serve as an original page on reversal. Changed card geometry or disabled animations retire the old texture. Other shell timings and gesture handling are unchanged.

Run `cargo test --locked --features vulkan --bin strata-shell -- scene_motion:: --include-ignored --test-threads=1` on a render node. This exercises 1,000 reversals, six simulated refresh rates from 60 to 240 Hz and an EGL readback across a reversal, including endpoint texture identities. For the live check, compare against 447e7f0 on a 1280×800 headless Weston seat. Set four fixed workspaces in a private settings profile. Click the visible side cards to visit the next and previous workspace, reverse six times, continue through a third page, and return from the last page to the first. Compare settled screenshots below the clock panel and count submitted frames from `STRATA_PROFILE_FRAMES`. All 35 comparisons matched: sampled at 125% and 200%, GLES at 150%, blit at 175%, and sampled with animations disabled at 100%. Each isolated switch submitted 16 frames with animations on and one with them off. No extra submission occurred in the 170 ms after each settled capture. This checks explicit switching within the overview, not physical variable refresh or a hardware gesture.

### ADR 050 — Batch rounded fills and borders without changing solid quads

[Rune’s instance kinds](https://github.com/anomalyco/rune/blob/872eb4bf1b507776e8c535fab1cadff72a31632b/crates/rune-paint/src/instance.rs) distinguish shapes, text and images. Keep the existing solid and textured pipelines. A rounded control needs four vectors (64 bytes): destination edges, half extents with radius and inset width, premultiplied fill and premultiplied border. The shader evaluates signed distance at each fragment and derives the antialiasing width from local coordinate derivatives. Coverage for the stroke and fill is disjoint. Each batch shares its scissor and painter order; cutouts must not be treated as transparent fills.

The dash now produces the same logical shapes for the live raster fallback and an opt-in Vulkan comparison. The [composition probe](RUNNING.md#vulkan-composition-check) draws the short and focused pills with three overlapping shapes in one five-instance draw per scale. It uses the existing per-frame mapped allocation, after the image bytes and sampled records. It checks all 30,720 pixels per device over five patterned frames. The original sampled and imported texture comparisons remain separate.

RADV and Lavapipe both passed with synchronization validation. An overlap at 200% exposed a real precision difference: at (74,49), one channel was 155 in the shell raster and 157 on Lavapipe. A second, independent reference rounds each source to UNORM8 with ties to even before blending. That predicts the full software pixel exactly. Require the ordinary one-level bound for changed pixels or an exact match to the alternative across all four channels within two levels of the raster. Untouched background pixels retain exact checks. This verifies the offscreen shape pipeline, not a migration of the desktop to Vulkan or a performance improvement.

### ADR 051 — Share the switcher’s immutable icon and glyph pages with Vulkan

[Rune’s text atlas](https://github.com/anomalyco/rune/blob/872eb4bf1b507776e8c535fab1cadff72a31632b/crates/rune-text/src/atlas.rs) separates page residency from placements. Strata already has a glyph cache and retained, packed sprite pages. Expose their immutable RGBA snapshots and regions instead of shaping text twice or adding a second packer. A page draws as one ordered instance batch with nearest sampling. The original rectangle determines UV edges even when the scissor hides its first texels. A moved page gets new placement records but retains its sampled image, view and descriptor. Hold the old allocation while comparing identities and keep the batch until its submission retires. Replacement with equally sized artwork still uploads new pixels.

The [validation script](RUNNING.md#vulkan-composition-check) exercises two sequences. The font-independent probe checks repeated tinted icons crossing a separate page. An explicit Vulkan test adds shaped glyphs from the same caption path used by the switcher. At each of five output scales, place, move and recolor the sprites. Compare readback with the unpacked sprites over an alternating premultiplied background. Outside actual coverage and after opaque writes the comparison is exact. A translucent source can differ by one UNORM8 step. In particular, a faint glyph can round up even if CPU integer division would leave a channel unchanged.

RADV and Lavapipe each passed 30 frames (184,320 pixels), including ten moves with no image uploads. Placement records are still written on moves. This is offscreen coverage, not a claim that the live switcher already selects the new renderer.

### ADR 052 — Fade indicators with foreground instance opacity

The volume, microphone and brightness overlays already supply immutable RGBA buffers. For sampled nested Vulkan presentation, wrap a matching buffer as a single sprite page and apply the current opacity to the instance. A fade reuses the resident image. The render worker tracks the previous and current bounds so that removal restores the underlying scene. Apply display color adjustments after blending.

Keep the indicator in the GLES target for screenshots and magnification. Use the existing GLES path when the page dimensions disagree, the presenter cannot stage it or the sampled client path is active. When a switcher and an indicator overlap, draw the switcher into the stage and keep the indicator above it.

Use the nested `--bridge` probe for upload counts, exact blended pixels and partial repairs. The `--indicator` fixture drives a mock backlight through the private keyboard and compares the visible overlay and its removal against GLES at five scales. This fixture exercises the shared drawing path through brightness only.

### ADR 053 — Draw indicators over sampled nested fullscreen clients

When the only visible shell element is a media indicator, keep an eligible nested fullscreen client in the sampled path. The client slot supplies acquire waits, the command buffer and the retirement fence. Borrow a separate foreground staging buffer for the immutable atlas and instance records. Flush noncoherent memory on both buffers and retire the client submission before returning either buffer for reuse. This relies on the synchronous fence wait in the nested presenter. An asynchronous presenter would need to track that dependency explicitly.

Draw the client stack and then the indicator in each repair rectangle before the display adjustment. Include the old and new indicator bounds in damage, including the final client-only frame. Keep the desktop snapshot for timed fade updates until the indicator expires. A screenshot still needs the complete GLES target. The next sampled frame reconstructs the client cache. Direct KMS scanout eligibility remains unchanged.

Use the private fullscreen indicator fixture in [Running Strata](RUNNING.md). Check the frame trace for a combined client repaint, partial repairs without another client upload on each side of the capture and a client-only repair on removal. Pixel comparison alone cannot distinguish this path from a successful fallback.

The render worker can receive another snapshot while the indicator is steady. Skip the nested fullscreen submission only when the ordered layer stamps (including commit and attachment), indicator start time, opacity and bounds, display adjustment and output size still match. Preserve the fade wakeup and invalidate this shortcut on swapchain recreation. For the no-capture GTK repaint replay, the original combined path submitted 39–41 frames across the five scales. With unchanged snapshots skipped it submitted 17–18. These are counts from a diagnostic run, with no latency or power conclusions.

### ADR 054 — Share foreground pages with native Vulkan stage transfers

A native stage submission can export a sync file and return before the device completes the command. Store the foreground with the output pair. Retire the pair’s command fences before replacing the batch or reusing its mapped bytes. Flush the separate sprite staging buffer before submitting the command. The pair owns the commands and drops them before the foreground resources. This GPU lifetime is independent of the replacing page flip required before writing a displayed output slot.

Use the same bounded page preparation for settled switcher artwork and transient indicators as the nested presenter. Only an explicit foreground submission can consume a fresh batch. Ordinary stage submissions discard the batch, including the black frame used to enter session lock. Keep the existing deferred flip and mirror retirement path. Capture and magnification continue to use GLES for those pixels.

The render-node test checks two alternating linear XRGB output images. It draws an eight-pixel-square white page over black with six opacity values, applies 80% brightness and compares every output pixel. The final two repairs remove the image from both slots. The test requires one 256-byte image upload. It exercises both exported and locally waited completion fences without a modeset. Physical KMS presentation still needs a dedicated test session.

### ADR 055 — Blend indicators into native sampled client frames

A fullscreen window with only a media indicator can use the native sampled client path. Keep direct plane eligibility restricted to an empty shell. When a direct plane still owns a buffer, use the existing composited handoff before sampling the client. Capture, magnification and other visible shell controls retain their normal fallback.

Draw the indicator over the client stack before the display adjustment. Include both the last presented and current bounds in damage, even when there is no client damage. The GPU fence protects imported client views and sprite staging memory. Only publish the new bounds alongside client layer stamps after every mirrored head has flipped. Skip a repeated hold frame only if the client, color and indicator still match and there is no pending submission or active direct plane.

The synchronized render-node fixture checks both rotating images, including a translucent page crossing a moving child, a black interlude on the primary output and independent 150% rendering on the secondary output. It checks that the foreground image is uploaded once per residency period and removed from both slots. The fixture simulates presentation acknowledgement and cannot establish physical flip timing.

### ADR 056 — Retain overview geometry across caption updates

Each overview root owns a title and app ID entity. XDG metadata events update its paint and accessibility subscription. The next picker refresh consumes the latest value once and keeps the existing preview layers when geometry, membership and style are unchanged. Destroying a toplevel retires its subscription even when an old preview still references the window.

Run the ignored `picker_caption` tests in a disposable desktop with private XDG directories, a private session bus, dbus-daemon and gdbus. They exercise XDG updates, sibling isolation, destruction and replacement, and two D-Bus banner replacements while checking retained panel and preview layout identity. These checks cover model updates and layout reuse, not GPU damage or presentation.

### ADR 057 — Cancel overview capture when its target disappears

A preview press captures the window, not its position in the tile list. Retire the drag on XDG destruction or removal from the preview layout. Keep the matching release reserved for the shell so a replacement client cannot receive it. Recheck input ownership on release because a menu, lock screen, search or grid can take over before another scene refresh. Apply the same ownership check to hit testing, keyboard navigation, activation and close requests.

The isolated `picker_capture_retires_on_destroy_and_modal_takeover` test routes pointer motion and button events through the compositor with live Wayland windows. It destroys the pressed window, creates a replacement before release, opens the grid during a second press and checks normal click activation. It invokes keyboard actions directly and checks the Wayland seat focus before and after activation.

### ADR 058 — Repaint settled overview captions from retained raster differences

Use the shell texture difference and the existing client preview damage tracker together when the overview is unobstructed. Require compatible snapshots on both sides of the change, including the same workspace, scale, panel, backdrop, preview bounds, ordered window trees and workspace peeks. Caption and badge changes can leave that geometry intact. A missing raster baseline, moving preview, changed layout or active scene transition keeps the full composition path. Backbuffer repair remains independent and can still require the entire image.

The nested picker fixture compares physical RGB pixels with forced full recomposition after three title-only commits and a separate client pixel update. It exercises the GLES stage presented through a sampled Vulkan swapchain. It does not establish native Vulkan composition or scanout.

### ADR 059 — Keep switcher artwork resident during indicator fades

Stage the indicator as the last page of the switcher batch when both are visible. Page opacity modulates the instance data independently of global opacity. The indicator can animate without forcing a switcher route change. Only the switcher pages remain in the retained stage description. The indicator still uses its own previous and current bounds. If the combined upload cannot fit, restore the switcher to GLES before presenting the indicator separately. Capture, magnification and scene motion retain their existing composition rules.

The private backlight fixture delays a level response until the switcher is open. The offscreen fixture fades a single page on a placement-only move and checks the independent premultiplied reference without uploading new texels.

### ADR 060 — Compose covered desktop stacks and flat panels in Vulkan

Walk the projected desktop front to back, preserving popup and subsurface order and rounding each tree origin independently. Stop importing once opaque coverage hides the rest of the output. Reverse the retained layers for painting. A single opaque backing can replace the output directly. When multiple tiles jointly cover it, initialize with black before drawing them. Use visible black only where the regular scene also omits wallpaper. If a panel completes the coverage proof, the worker verifies every alpha byte before trusting that raster revision.

The flat panel is a device-pixel foreground page. A changed revision damages the old and new bounds. With an unchanged panel, replay the page only inside the backing image repairs. Publish the panel stamp alongside client layer stamps after successful presentation. Track sampled surface IDs for callback delivery, including on unchanged frames, so an occluded window does not inherit another window's completion.

Direct scanout remains restricted to eligible fullscreen windows. Uncovered wallpaper, panel blur or gradients, active borders, unsupported imports and exhausted layer budgets use the existing composition path. The sampled path avoids GLES scene composition but panel rasterization still runs on the CPU.

### ADR 061 — Sample the wallpaper beneath exposed client stacks

An output with visible wallpaper can use client composition even with zero mapped windows. The worker uses the shared wallpaper decoder and cover crop, stages a bounded RGBA image once and records its transfer before sampling the first repaired image. Retire the upload after successful presentation. Keep the sampled image across temporary GLES routes, while discarding client attachments and invalidating presentation history. A selection, light preference, viewport or logical crop change invalidates the background.

An empty client list with a presented wallpaper is a valid damage baseline. Opening a window damages its visible footprint and any changed panel. A proven opaque stack or an opaque panel covering the last gap still avoids wallpaper work. Unsupported dimensions, upload allocation failures or unavailable filtering return to ordinary composition.

### ADR 062 — Draw the panel gradient and transient feedback in the desktop submission

When the panel requires no backdrop filter, draw the directional gradient after the client stack and before the panel raster. Compute coverage from device coordinates and the configured top and bottom radii so a partial repair preserves the original gradient. Reserve a separate instance for this draw. Overview underlays still use the existing scene pass.

Stage the panel and optional media indicator together, with independent opacity. Track panel revision and gradient separately from the previous and current indicator rectangles. A fade then repairs the indicator over the retained desktop without adding the entire unchanged panel to damage. The native output publishes these bounds only after the replacing flip. Unsupported layouts and capture still use the ordinary composition path.

### ADR 063 — Filter the sampled desktop behind a Gaussian panel

For a visible Gaussian panel with no active effects, replay the wallpaper and client stack into an RGBA8 strip covering the panel and its vertical sampling halo. Keep the output viewport and clip to the strip. Filter horizontally into a second strip, then apply the vertical kernel and corner coverage directly to the destination before drawing panel content, indicators and display adjustments. Both strips belong to the output cache and are regenerated only when repair intersects the panel.

Expand client damage by the Gaussian footprint and clip the expansion to the panel. Keep the last presented filter parameters separate from scratch allocation state so a failed submission cannot advance damage history. Other methods, active effects and unavailable attachments retain the GLES route.

### ADR 064 — Retain the filtered panel across destination repairs

The horizontal pass consumes the raw strip before the vertical pass overwrites it with the rounded, premultiplied result. Reusing that allocation keeps the cache at two images. The display list samples the result before drawing panel foreground and output adjustments. This replaces ADR 063's vertical pass into the destination.

Invalidate the cache from visible desktop damage reaching the panel, wallpaper changes and filter parameters before adding foreground damage or buffer history. Publish validity after presentation. Drop the strip when leaving the sampled stack or disabling the blur. A missed flip or abandoned submission cannot make a pending result reusable.

### ADR 065 — Chain pointwise effects on the Gaussian panel strip

Extract active color, luminosity, RGB-to-HSL and HSL-to-RGB stages in profile order. Each stage reads one texel per output pixel, so the existing Gaussian damage footprint still applies. An unsupported active stage sends the entire profile through ordinary composition. Changes in stage order or parameters invalidate the cached result.

Alternate the two strip images after the vertical pass. Store each intermediate in RGBA8 to preserve the existing stage boundaries, apply corner coverage only on the last pass and sample the final image according to pass count. Reserve one instance per stage up to the configuration limit of 32. The shader follows the bundled BMS blend modes and color conversion conventions.

### ADR 066 — Resolve spatial dependencies for panel scaling

Pixelization expands into downscale and upscale passes. Preserve the GLES lower-left block origin, partial edge blocks, sampling weights and per-pass opacity. Use integer division in Vulkan and pixel centers in GLES to keep exact block boundaries stable on drivers that approximate division with a reciprocal. This can correct a one-pixel shift at block edges in existing GLES profiles.

For a full-opacity pair, walk backward from the visible panel to resolve each pass's required rows. Store the reduced rows at the top of the temporary image. Expand client damage and the Gaussian input strip by at most one block minus one pixel per pair. Standalone scales and fractional mixes can read distant desktop rows. They conservatively use full-height intermediates and invalidate the panel on any desktop damage. Profiles still allow 32 configured stages, with room for 64 scale passes.

### ADR 067 — Track derivative neighbors and profile masks in panel effects

Each derivative expands the damage footprint by one device pixel. The centered difference and Laplacian request an additional input row below their output. The forward difference reads upward and rightward, accounting for the inverted GLES texture axis. The first two operations zero incomplete neighborhoods. The Laplacian clamps missing neighbors to the edge texel. Explicit texel-center clamping also corrects opposite-edge sampling on GLES intermediates with repeat wrapping.

A profile corner stage applies its own scaled top and bottom radii at its position in the chain. Its bounds stay at the panel height even when a subsequent filter needs more rows. The final panel silhouette remains independent of this mask.

### ADR 068 — Cache a Dual Kawase panel pyramid and anchor noise to output pixels

Use the GLES radius-to-variance calculation for the base Dual Kawase method. Allocate the upper strip at each rounded-up half resolution and derive sampling coordinates from the full level extents. Include a conservative six coarsest-level texels of support in allocation and damage. Keep the unfiltered parent readable for the first fractional return pass, then reuse earlier levels after their last read. A single-level pyramid blends against the raw strip. Zero radius uses the zero-offset Gaussian path. Ordered Dual Kawase effect stages with their own brightness, masks and opacity still require ordinary composition.

Noise uses bottom-origin output pixel centers so its pattern remains stationary across partial repairs. The wallpaper destination follows the rounded physical workspace edges before viewport clipping, matching Smithay at fractional scales. The decoded canvas continues to use the actual viewport size.

### ADR 069 — Reuse pyramid levels across ordered Dual Kawase effects

A panel can apply ordered Dual Kawase stages after either base filter. Extract each stage's scaled radius, fractional blend, brightness, opacity and corner radii. Walk backward through the stages to include the combined sampling footprint in the strip and damage calculation. Reserve space for the configured pass limit, including a single output pass for zero-radius effects.

Use one pyramid per output sized to the deepest request. Allocate an additional parent-sized image only for depths that need a fractional return pass. Preserve the current input until the last upsample resolves brightness and opacity, adds the profile dither and applies the profile mask. Exchange the two strip images once per completed stage. The independent panel silhouette is applied at the end.

### ADR 070 — Advance panel waves on the output worker

Use the shared wave phase and resize easing on the render thread. Limit wave updates to 30 Hz, schedule the earlier of the next wave tick and indicator hold expiry, and retain output-cadence fades. Stop the wave timer when motion is disabled or settled and clear it on lock and disconnect. Retained frames use the existing presentation path without advancing dispatch callbacks.

Wave displacement can address distant pixels. Allocate full-height intermediates for these profiles and conservatively invalidate the input on desktop damage. Preserve the input to the first wave in a separate GPU image until the desktop or filter configuration changes. Phase-only updates start with the first wave and replay subsequent stages, including the final panel silhouette. Publish cache validity after successful presentation. The additional full-height image increases memory usage for wave profiles.

### ADR 071 — Resolve panel image overlays on the presentation worker

The image worker decodes each requested path once and can return bounded, premultiplied RGBA pixels without a GLES upload. Keep the desktop snapshot while requests are pending so the asset wake can refresh an idle panel. Use the decoded allocation's identity in the filter cache. A missing or pending image passes through its input. A GLES fallback can upload the retained pixels without decoding again.

Cache one Vulkan image per path and decoded generation in the panel band. Record pending transfers before sampling and retire staging after presentation. Original dimensions determine logical tile spacing even when decoding reduces the texture to 512 pixels on its longest edge. Stretch and width-fit mappings use the full output size. Wrap tile neighbors independently and use texel centers in GLES to avoid reciprocal rounding seams on non-power-of-two tiles.

### ADR 072 — Render ordered panel refraction on Vulkan

Expand a positive glass blur radius into an undithered Dual Kawase pass immediately before the lens. Preserve the preblur and profile edge mask at zero effect opacity. The lens uses top-left device pixels for the panel boundary and full output coordinates for zoom, mirrored sampling, dispersion and glow. Apply the panel silhouette only on the last stage.

Allocate the lens pipeline only for profiles that use it. Allow three additional 48-byte instance slots per configured stage for the 128-byte lens record following a maximum-depth preblur. Zoom and displacement can read distant rows, so these profiles use full-height intermediate images and invalidate cached backdrop content on desktop damage. This trades memory and bandwidth for conservative repair.

### ADR 073 — Bound unit-zoom glass damage and intermediate rows

At unit zoom the glass band fits within half the panel height. Bound displacement by the bend profile, strength and maximum channel spread. Include the longer of that displacement and the three inward glow taps, plus the sampler inset and interpolation margin. Use the same bound for damage, allocation and backward pass dependencies. Keep output-wide dependencies for non-unit zoom. This narrows ADR 072's full-height allocation rule.

With a 40-pixel panel at 125% scale, default glass and a 22-logical-pixel Gaussian, the distant patch in the nested panel halo fixture damaged 6,241 pixels compared with 57,441 before. An odd-size two-lens stress profile with maximum fringing and falloff still differed from GLES by up to 12 red levels at the top edge. The previous full-height Vulkan path reproduced that difference. All six Vulkan captures matched exactly between builds.

### ADR 074 — Integrate glass dispersion in premultiplied color

The seven dispersion taps can cross a previous stage's translucent mask. Unpremultiplying each tap before weighting allowed nearly transparent RGBA8 samples to dominate the red or blue result. In both renderers, sum premultiplied color and coverage with the same spectral weights, then divide each channel by its accumulated coverage. Where a channel has no coverage, use the central sample. Keep the seven-tap mean alpha. This changes fringing near transparency and preserves the opaque kernel.

Snap the GLES 1:1 refraction pass to pixel centers before evaluating the lens. With a 17.5-pixel lens band, interpolation error selected different branches along rows 17 and 22 of a 40-pixel panel. A mirrored 0.7 zoom over another glass mask exposed the discontinuity. The maximum Vulkan versus GLES difference fell from 46 to two channel levels there and from 12 to two in ADR 073's odd-size stress case.

### ADR 075 — Keep focus outlines on the sampled desktop

Resolve the active window outline from the same logical bounds, accent or custom color, corner setting and width on both renderers. Preserve the full window geometry at output seams. Pack one rounded instance outside the filter input list and draw after panel effects and before foreground sprites. Keep direct scanout and fullscreen sampling ineligible while a focus outline is present.

Compare the outline and scale with the last presented values. Repair the old and new edge strips including rounded corners and antialiasing. Add these after backdrop invalidation so a focus-only change can reuse the filtered desktop. Cycle previews and tiling assistance retain their existing composition paths.

### ADR 076 — Sample direct window-cycle previews

Direct cycling reorders the captured desktop without a popup. Allow this on sampled non-fullscreen desktops while keeping snapshot reuse disabled throughout selection. Resolve the cycle outline before the ordinary focus outline in both renderers. Use the square accent outline and configured cycle width during selection, then damage both old and new outline bounds on cancel or accept. Popup switchers and fullscreen previews retain their previous paths.

### ADR 077 — Compose fullscreen cycle previews from the projected stack

Fullscreen eligibility describes the live front window. The cycle snapshot can temporarily raise a floating, maximized or fullscreen candidate above it. Block direct scanout during direct cycling and sample the complete projected stack with its original black or wallpaper backing. Keep the panel hidden until the live selection changes. After cancellation the ordinary fullscreen path can resume.

A window can briefly report empty geometry while mapping. Skip empty outlines and repair the full visible extent of thin windows before constructing any inset rectangle. This avoids negative Smithay sizes during damage calculation.

### ADR 078 — Share the sampled desktop backdrop with panel popovers

Quick Settings and Calendar use the existing shell raster for their foreground. When blur is visible, filter the desktop through the lowest visible crop plus the sampling halo. Draw the panel crop before the focus outline and the popup crop after it. Use device-pixel texture loads and independent rounded coverage. Exclude panel gradients from the filter input. Expand desktop damage separately against each crop and retain the existing raster bounds for removing the foreground.

A popup can use its own output-relative pipeline when the panel has no visible blur. Two blurred surfaces can share matching active pipelines. Different simultaneous filters, surface-local stages, weather, active transitions and stacked banners retain the existing fallback. Large popovers increase the intermediate texture height and raster upload size.

### ADR 079 — Composite standalone notification banners on the sampled desktop

Quick Settings and Calendar suppress the current banner. A standalone banner can therefore use the same rounded backdrop crop and foreground raster. Exclude split underlays and preserve fallback when filter profiles cannot share a backdrop. Keep a visible banner distinct from an empty shell even with an opaque fill or disabled blur.

While a banner covers fullscreen content, sample the projected window stack and stage the banner raster without adding a hidden panel gradient. Resume ordinary fullscreen eligibility once the banner disappears.

### ADR 080 — Separate panel and popup filters when profiles differ

Keep a single backdrop for matching output-relative pipelines. When both consumers need blur and the profiles differ, allocate a second band for the popup. Both passes read the same desktop layer prefix before gradients, masks or outlines. Each has its own instance range, image cache, sampling footprint and validity. Resolve image paths together so a decode requested by either consumer remains live. Compare each filter against the original desktop damage before adding composite repairs.

This removes ADR 078's restriction on different simultaneous filters. The second pass costs additional intermediate storage and desktop reads while active. Popup stages using surface-relative coordinates still require GLES. Panel-local stages can coexist with an output-relative popup.
