# Strata Shell — Vulkan architecture and migration RFC

Status: Proposed | Target: Linux Wayland desktop shell and compositor

## 1. Objectives and non-goals

Build a Vulkan-first compositor and native shell with a GNOME/Libadwaita-inspired visual language, typed Rust styling, low idle power, smooth high-refresh animation and unified window/UI composition. Retain GLES as a build-time optional, runtime-selectable compatibility backend. Preserve existing working behavior through incremental migration rather than a big-bang rewrite.

Do not embed a second application runtime, require a browser, make GLES the conceptual model for Vulkan, or introduce an ECS merely for architectural fashion. Do not promise performance gains without measurements. Treat the following as proposed designs, not a verified inventory of the current Strata, Rune or GPUI source trees.

## 2. Target architecture

```text
Shell components / typed theme / accessibility
                 |
Reactive entities + declarative widgets + retained scene
                 |
Incremental layout / text / animation / hit testing
                 |
Immutable per-output scene snapshot + damage
                 |
Render extraction -> preparation -> render graph
                 |
         +-------+-------+
         |               |
    Native Vulkan    Optional GLES
         |               |
         +-------+-------+
                 |
Smithay: buffers / Wayland / DRM-KMS / input
Calloop: event dispatch / timers / completion notifications
```

Suggested crate boundaries (introduce only when useful): strata-shell, strata-ui, strata-scene, strata-motion, strata-style, strata-render, strata-render-vk, strata-render-gles, strata-compositor. Keep common geometry, resource handles, damage and color metadata independent of graphics APIs. Do not expose Vulkan handles to widgets. Avoid a lowest-common-denominator graphics abstraction: share rendering intent, not command-buffer mechanics.

## 3. GPUI: what to inherit in depth

GPUI is the reference for application state and interaction architecture. Study the upstream implementation before extracting code; names and interfaces may change.

### 3.1 Entities, ownership and reactive updates

Adopt typed generational entity handles, weak handles for subscriptions, explicit update contexts and deterministic lifetime management. Model persistent shell state (workspace, notification, quick settings, search) separately from transient element construction. A mutation should mark only affected subscribers dirty. Coalesce notifications per event-loop iteration; avoid global redraws and reference cycles. Use stable keys for lists and windows. Prefer a single authoritative state owner, with worker threads returning messages rather than mutating the live UI tree.

Acceptance: updating one notification does not rebuild unrelated panels or relayout the overview. Destroying a window invalidates its handle and cancels associated subscriptions safely.

### 3.2 Declarative element construction and retained caches

Borrow GPUI's ergonomic Rust element builders, composition and staged layout/paint model. Separate widget description from retained layout, interaction and GPU resource caches. Define explicit measure, layout, prepaint and paint phases; keep paint free of state mutations. Cache by stable identity, constraints, scale, theme revision and content revision. Use Taffy for flex/grid where appropriate; use specialized layout for workspaces and window thumbnails.

Do not copy a full per-frame rebuild strategy if it conflicts with Strata's incremental damage model. Rebuild only dirty subtrees; distinguish layout, paint, transform and accessibility invalidation.

### 3.3 Input, focus and actions

Adopt hierarchical event routing, typed actions, contextual keybindings, focus handles and explicit pointer capture. Build hit-test data during scene preparation; account for transforms, clipping, output scale and z-order. Separate shell focus from Wayland seat/client focus. Compositor grabs, lock screen and privileged shortcuts must override ordinary widget dispatch. Support keyboard navigation, IME, clipboard, drag-and-drop and accessibility semantics without bypassing Wayland security boundaries.

### 3.4 Text and lists

Study GPUI's text layout caching, glyph atlases, clipping, list virtualization and scroll state. Use Parley or another validated shaping stack with font fallback, bidi, grapheme boundaries and fractional scale. Cache shaped runs independently of color; retain atlas entries until GPU completion. Virtualize app search and notification history. Do not inherit editor-specific text machinery unless a shell feature needs it.

### 3.5 Rendering and testing ideas

Study GPUI's scene primitive batching, texture atlas management, clipping and ordered paint lists. Preserve blending order; batch compatible adjacent primitives, not arbitrary translucent layers. Borrow deterministic test contexts and synthetic input patterns, but implement them against Strata's compositor clock and headless output. Do not import GPUI's window creation, platform event loop or GPU device ownership.

## 4. Rune: what to inherit in depth

Rune is a reference for visual primitives, animation and authoring ergonomics. The following are extraction candidates or designs to evaluate, not claims that every capability is independently packaged or available at a particular revision.

### 4.1 Instanced SDF primitives

Implement a compact GPU instance record containing bounds, transform, corner radii, border width, fill/material ID, clip ID and texture reference. Render rounded rectangles, pills, borders and simple shadows analytically using signed distance functions and derivative-based antialiasing. Use premultiplied alpha consistently. Batch by compatible pipeline, clip and blend state while retaining painter order. Use dedicated glyph and image paths; do not force arbitrary vector paths into a rectangle SDF shader.

Vulkan: use persistent mapped upload rings, instanced draws and optionally descriptor indexing. GLES: use instanced attributes and texture batches. Benchmark instance bandwidth, fragment overdraw and shader complexity before adding indirect draws. Prefer simpler draws when CPU overhead is already negligible.

### 4.2 Motion engine

Use interruptible springs with position and velocity continuity. Store target, velocity, damping and stiffness; integrate against a monotonic clock using an analytic solution or stable bounded timestep. Animate transforms and opacity without relayout when possible. Support reduced motion, deterministic replay, gesture-driven progress and per-output refresh. Stop scheduling frames once animations settle. Compute damage from old and new visual bounds including shadow/blur expansion.

### 4.3 Materials and effects

Create typed materials for solid fills, gradients, borders, elevation, translucency and backdrop blur. Keep backdrop sampling compositor-owned: a widget declares an effect, the render graph resolves the required scene region. Cache blurred backgrounds until dependencies change; use downsampled separable or dual-filter blur where quality permits. Avoid full-output blur passes for small popovers. Handle color spaces and premultiplication explicitly. Never sample protected or lock-screen-inaccessible content.

### 4.4 Styling and components

Adopt composable builders, typed design tokens and reusable component recipes. Define semantic colors, spacing, radii, typography, motion and elevation tokens; support light/dark, high contrast and reduced motion. Build buttons, switches, sliders, menus, popovers, lists and search fields as shell-native components. Theme changes invalidate only relevant caches. Keep accessibility roles and state separate from paint primitives.

### 4.5 Headless visual development

Build a deterministic headless output using the same renderer and scene pipeline. Provide screenshot capture, scripted input, fixed animation clocks and component galleries. Test multiple scales, long translations, RTL, focus, hover and reduced motion. Compare screenshots with tolerance for driver-specific raster differences. This is especially valuable for coding agents: require actual screenshots and interaction tests rather than trusting compilation.

### 4.6 Extraction policy

First inspect Rune's renderer, motion, layout and test boundaries. Reuse standalone crates if they do not take ownership of the window, device, queue or event loop. Otherwise adapt small algorithms or independently implement the design. Do not vendor a complete framework merely to reuse a shader. Pin upstream commits, record provenance and verify file-level licenses and transitive dependencies before copying code. Apply the same policy to GPUI; do not assume all files in a larger repository share one license.

## 5. Native Vulkan backend

Use ash and a validated allocator (gpu-allocator or vk-mem). Smithay supplies compositor infrastructure and Vulkan discovery helpers where available; verify the exact pinned version. A complete Vulkan renderer remains a separate engineering task. Evaluate viewport-vulkan as a prototype/reference, not a trusted production dependency. Compare wlroots' Vulkan renderer for Linux interop and Niri/COSMIC for Smithay integration.

### 5.1 Capability tiers

- Primary: Vulkan 1.3 with dynamic rendering and synchronization2 enabled, plus required Linux external-memory and synchronization capabilities.
- Enhanced: Vulkan 1.4 or extensions for optional improvements such as dynamic rendering local read, only where beneficial.
- Optional Vulkan 1.2 path: equivalent extensions if maintenance and hardware coverage justify it.
- GLES: independently selectable fallback; do not require Vulkan loader availability when building GLES-only.

Probe actual features, queue families, external handle types, format/modifier combinations and driver limits. Version alone is insufficient. Log precise reasons for fallback. Select backend at startup; live device-loss recovery is a separate project.

### 5.2 Linux interop and presentation

Match Vulkan physical device to DRM render/primary nodes. Negotiate DMA-BUF formats and modifiers, plane layouts and import/export support. Handle multi-plane formats, FD ownership, external memory allocation constraints and queue-family ownership. Advertise only tested import capabilities through Wayland feedback. Import SHM buffers via staged uploads. Allocate scanout-capable output buffers through an appropriate GBM/DRM-compatible path; validate modifier and framebuffer compatibility. Use DRM atomic commits and page-flip events for native outputs, WSI only for nested/test windows where appropriate.

Implement explicit acquire/release synchronization, including sync_file or DRM syncobj timeline integration as supported by the protocol and driver. Internal Vulkan timeline semaphores are not a substitute for external fence interoperability. Retain client buffers and GPU resources until all consumers finish; release exactly once at the correct protocol boundary. Never rely on queueWaitIdle in the steady-state frame path. Handle failed imports, hotplug, suspend, device loss and multi-GPU transfers explicitly.

### 5.3 Render graph and scheduling

Extract immutable scene snapshots per output. Prepare draw data and resource uploads off the event thread where safe. Maintain bounded frames in flight and a latest-state policy; avoid a deep queue that increases input latency. Schedule relative to presentation deadlines, not a fixed busy timer. Track resource access and image layouts; use synchronization2 barriers with precise scopes. Start with a graphics queue; add asynchronous compute only after profiling overlap and ownership costs.

Render graph passes: client surface composition, shell primitives, backdrop effects, overlays, color conversion and presentation. Cull occluded content conservatively. Track buffer age and damage history per swapchain/scanout image; redraw full output if history is invalid. Expand damage for filtering, transforms and effects. Direct scanout and hardware planes take precedence when eligible; fall back to composition without visual discontinuities.

### 5.4 Optimization order

First eliminate unnecessary frames, copies, full-screen passes and synchronization stalls. Then optimize CPU batching, upload rings, descriptor reuse, glyph/image atlases and pipeline caches. Consider descriptor indexing, indirect draws, subgroup compute and graphics pipeline libraries only with measured bottlenecks. Avoid GPU-driven complexity for tiny shell scenes. Maintain a simple path for debugging and driver workarounds.

## 6. Migration roadmap and gates

### Phase 0 — Baseline and inventory
- Pin current revision; document renderer, event loop, UI and damage ownership. Capture repeatable baseline traces and screenshots.
- Gate: reproducible build and benchmark fixtures; no unverified claims about existing optimizations.

### Phase 1 — Backend separation
- Extract backend-neutral scene snapshot, resource lifetime contracts, output capabilities and damage representation. Wrap current GLES implementation without changing behavior.
- Gate: GLES visual parity, no measurable regression beyond benchmark noise; GLES-only build works.

### Phase 2 — Vulkan bring-up
- Audit viewport-vulkan; implement device selection, allocator, command pools, upload ring, headless/nested rendering and validation layers.
- Gate: render deterministic test scene; no validation errors; clean resource destruction.

### Phase 3 — Native compositor interop
- Implement DMA-BUF/SHM import, DRM-compatible output allocation, explicit sync, atomic presentation and buffer release. Add format/modifier negotiation and fallback.
- Gate: real Wayland clients display correctly; stress buffer churn, resize and disconnect without corruption or leaks.

### Phase 4 — Composition parity
- Port clipping, transforms, opacity, fractional scaling, multi-output and cursor rendering. Implement damage history, occlusion and direct scanout eligibility.
- Gate: reference screenshot parity and correct partial repaint; fullscreen scanout verified; hotplug and mixed refresh tested.

### Phase 5 — GPUI-inspired UI refactor
- Introduce typed entities, subscriptions, stable keys, staged layout/paint and dirty flags. Migrate one vertical slice (quick settings or panel) before expanding.
- Gate: local state change invalidates only affected subtree; focus, keyboard and pointer behavior tested.

### Phase 6 — Rune-inspired renderer and motion
- Implement instanced SDF primitives, glyph/image atlases, typed materials and interruptible springs. Port components incrementally; keep GLES equivalents.
- Gate: screenshot parity at multiple scales, smooth interrupted animations, no continuous frames after settling.

### Phase 7 — Render graph and effects
- Introduce resource dependency tracking, bounded pipelining, cached backdrop blur and effect-aware damage. Add GPU timestamps.
- Gate: no synchronization validation errors; no stale blur or partial damage artifacts; latency does not regress.

### Phase 8 — Measured optimization
- Test descriptor indexing, indirect batching, compute blur and upload optimizations individually. Compare A/B against the previous stable revision.
- Gate: retain only statistically meaningful improvements or justified maintainability changes; no correctness regressions.

### Phase 9 — Compatibility and release
- Validate AMD, Intel and NVIDIA where hardware is available; test hybrid GPUs, suspend/resume, lock screen, output hotplug, mixed DPI, VRR and failure recovery. Verify accessibility and security boundaries.
- Gate: explicit hardware support matrix; backend override and safe fallback; documented known limitations. Do not claim hardware coverage not tested.

## 7. Benchmark and acceptance protocol

Use identical resolution, refresh, driver, power settings, clients and workloads. Warm caches separately from cold-start tests. Run repeated samples, report median and p95/p99 with variability. Measure CPU event/render time, GPU pass times, missed presentation deadlines, input-to-presentation latency, idle wakeups, CPU/GPU utilization, memory/VRAM and power where measurable. GPU timestamps alone do not measure end-to-end latency.

Workloads: idle desktop; single fullscreen direct scanout; scrolling terminal/browser; 10/30/100 windows; overview transition; quick settings blur; notification burst; mixed-DPI multi-monitor; 4K 60/144 Hz; client buffer churn. Frame budgets: 16.67 ms at 60 Hz, 8.33 ms at 120 Hz, 6.94 ms at 144 Hz. These are display intervals, not available GPU-only budgets. Aim for substantial headroom, zero avoidable idle frames and no visual regressions. Establish numeric regression thresholds from baseline variance before enforcing them.

## 8. Agent implementation rules

- One independently reviewable change per PR; preserve a working backend and bisectability.
- Inspect existing code before introducing duplicate systems; document decisions in ADRs.
- No speculative optimizations without profiling; include before/after measurements and reproducible commands.
- Test resource ownership, synchronization and damage correctness before performance tuning.
- Use validation layers, unit tests, headless screenshots, integration tests and real hardware tests as appropriate; distinguish executed tests from planned tests.
- Do not silently disable features to improve benchmarks. Report blockers, unsupported hardware and deviations.

## 9. Upstream reference map

These are starting points for source inspection; pin and verify exact revisions before implementation.

- GPUI: https://github.com/zed-industries/zed (crates/gpui); https://www.gpui.rs/
- Rune: https://github.com/anomalyco/rune (verify repository and current module boundaries)
- Smithay: https://github.com/Smithay/smithay
- Calloop: https://github.com/Smithay/calloop
- Experimental renderer: https://github.com/codebam/viewport-vulkan
- Niri: https://github.com/YaLTeR/niri
- COSMIC compositor: https://github.com/pop-os/cosmic-comp
- Vulkan specification: https://docs.vulkan.org/spec/latest/
- Wayland protocols: https://gitlab.freedesktop.org/wayland/wayland-protocols
- Taffy: https://github.com/DioxusLabs/taffy
- Parley: https://github.com/linebender/parley
- AccessKit: https://github.com/AccessKit/accesskit

## 10. Final decision

Own the shell runtime and compositor integration. Reuse proven standalone libraries; adapt GPUI's state and interaction patterns and Rune's visual and motion patterns. Native Vulkan is the primary implementation, GLES is optional, and correctness and measured performance determine which optimizations survive. Avoid a wholesale rewrite until the first Vulkan vertical slice proves the architecture.
