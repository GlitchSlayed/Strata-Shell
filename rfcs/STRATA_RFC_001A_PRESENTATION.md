# RFC 001-A — Native Presentation, Frame Scheduling & Low-Latency Architecture

**Status:** Proposed implementation specification  
**Parent:** RFC 001 — Vulkan Architecture & Migration  
**Dependencies:** Smithay, Calloop, native Vulkan backend, optional GLES backend  
**Related:** RFC 002 observability; RFC 003 extensions; RFC 004 parity and design; RFC 005 optimization

## 1. Objectives and normative language

Strata SHALL provide smooth, deadline-aware presentation with minimal input latency and idle overhead. Presentation is a native compositor responsibility, not an extension or application swapchain policy. SHALL denotes a requirement; SHOULD denotes a preferred approach requiring justification if omitted. Hardware-dependent functionality SHALL be capability-gated.

Target high-refresh and mixed-refresh desktops, including 60–360 Hz where supported. Do not equate rendering throughput with smoothness or responsiveness. Preserve correctness, visual quality and power efficiency. No claim of superiority over GNOME is accepted without equivalent measurements.

## 2. Ownership and integration

Establish a presentation subsystem (suggested crate: `strata-presentation`) owning per-output deadlines, buffer lifecycle policy, frame admission, presentation feedback and scheduling. Smithay remains responsible for Wayland and DRM/KMS infrastructure; reuse its existing allocator, DRM compositor and synchronization facilities where compatible. Audit the pinned revision before introducing replacements. Calloop dispatches readiness and timer events without busy polling.

The renderer owns GPU resources and submission; the scene owns visibility and damage; presentation owns when work is admitted and displayed. Keep backend-neutral policy separate from Vulkan and GLES synchronization details. Do not impose a window-system swapchain abstraction on native KMS outputs. Nested Wayland/windowed backends may use their appropriate presentation mechanisms and must report different capabilities.

## 3. Native buffering policy

Expose per-output configuration with global defaults:

- **Double:** two composition buffers where feasible, bounded work in flight; prioritize latency.
- **Dynamic triple (default):** permit a third composition buffer when measured deadline pressure or buffer availability warrants it. Return to the lower-depth policy with hysteresis after recovery.
- **Fixed triple:** maintain three available composition buffers where feasible; still bound queued frames independently.

Buffer count, CPU preparation depth, GPU submissions in flight and pending KMS commits are distinct controls. A third buffer MUST NOT imply a permanently queued extra frame. Track each separately. Never reuse a buffer before GPU completion and scanout release. Retire resources safely when changing modes, resizing, hotplugging or recovering from device errors. Do not require a session restart for supported policy changes.

Prefer newest eligible shell snapshots before submission; coalesce superseded work only when client FIFO, acquire/release and presentation semantics permit. Do not discard committed client buffers or feedback obligations indiscriminately. Native KMS does not expose Vulkan mailbox/immediate present modes directly; implement equivalent policies only where kernel and protocol constraints allow.

## 4. Deadline-aware scheduling

Maintain independent state per output: refresh interval, last actual presentation, predicted next deadline, CPU preparation distribution, GPU completion distribution, commit overhead, safety margin, damage and pending work. Use monotonic timestamps and explicitly correlate clock domains.

Predict render start from deadline minus estimated critical-path duration and safety margin. Account for CPU/GPU overlap rather than blindly summing all stages. Use robust recent timing distributions, conservative cold-start estimates and bounded adaptation. Increase margins after misses and reduce them cautiously after sustained success. Avoid oscillation between buffering modes.

At 240 Hz the nominal interval is 4.167 ms; an illustrative 0.4 ms CPU preparation, 1.4 ms GPU execution and 0.4 ms margin leave 1.967 ms in a sequential model. These are example settings, not measured Strata performance or guaranteed budgets.

Wake only for actual damage, eligible client work, active visible animations, required protocol events or scheduled deadlines. No periodic render loop on static outputs. Coalesce damage and state updates; retain pending work when no buffer is available. Handle missed deadlines without spinning or repeatedly submitting obsolete work.

## 5. Input latency and frame preparation

Process input promptly independently of GPU waits. Sample latest eligible pointer and visual state before final submission. Support late latching of safe transforms only with correct resource ownership, synchronization, damage and hit-test consistency. Never mutate in-flight GPU data unsafely.

Pipeline immutable scene snapshots, CPU preparation and GPU execution with bounded queues. Apply backpressure rather than accumulating stale frames. Prioritize input and presentation deadlines over noncritical background work. Hardware cursor updates SHOULD avoid full composition where supported. Keep software cursor fallback correct, including capture and transformed outputs.

## 6. Vulkan and GLES synchronization

Use Vulkan 1.3 as the primary baseline, optional 1.4 capabilities and capability-driven extensions. Prefer synchronization2, timeline semaphores for internal sequencing, and appropriate external semaphore/fence interoperability for DMA-BUF and DRM sync objects. Do not assume internal timeline semaphores can be exported directly as sync-file fences. Use supported bridging mechanisms and explicit ownership transitions.

Avoid steady-state queue/device idle waits and CPU blocking on GPU completion. Use asynchronous completion notification where practical. Correctly manage imported client buffers, acquire/release synchronization, format modifiers, multi-GPU transfers and KMS in/out fences. GLES SHALL retain equivalent scheduling policy with supported EGL/GL synchronization and documented fallbacks. Handle unsupported explicit synchronization conservatively.

## 7. Direct scanout, planes and VRR

Attempt direct scanout for eligible surfaces and hardware overlays when beneficial. Validate format/modifier, scaling, transform, color pipeline, protection, capture and effect constraints using DRM capabilities and atomic testing where appropriate. Fall back to composition without visible glitches. Do not disable necessary effects silently. Preserve cursor plane eligibility independently.

Support VRR off, automatic and enabled-when-supported policies. Respect output ranges, low-framerate behavior, driver limitations and multi-output constraints. Avoid generating artificial frames solely to maintain VRR unless a documented hardware requirement justifies it. Test transitions between fixed refresh, VRR and direct scanout.

Optional tearing requires explicit user permission, applicable client preference and supported asynchronous presentation. Default off. Never promise tearing or VRR support on unsupported hardware. Provide per-application gaming overrides, with deterministic precedence and safe defaults. Support DRM leasing where applicable and avoid interfering with leased outputs.

## 8. Protocol coverage

Audit Smithay support and implement or integrate as needed: `wp_presentation`, `wp_tearing_control_v1`, `wp_linux_drm_syncobj_v1`, `zwp_linux_dmabuf_v1`, `wp_commit_timing_v1`, `wp_fifo_v1`, `wp_fractional_scale_v1`, `wp_viewporter`, and relevant DRM atomic, VRR and plane interfaces. Advertise only correctly implemented protocol versions. Respect frame callback throttling, feedback for discarded presentations, buffer release and client ordering. Verify exact protocol availability against pinned dependencies; this RFC does not assert current support.

## 9. GPU-native UI, materials and Strata Blur

Native shell, Sanket components and extension UI share the same GPU-native primitive and material pipeline. Keep layout, text shaping and input semantics CPU-side with incremental caching; render SDF geometry, glyphs, gradients, transforms and effects on GPU. Persist scene resources and upload changed data only.

Strata Blur SHALL integrate with presentation deadlines and render graph dependencies. Reuse compatible blur pyramids, cached backdrops and regional results; expand damage by the filter footprint and account for scaling, occlusion, backdrop ordering and color space. Never reuse a stale or incompatible backdrop. Static blur must not independently schedule frames. Evaluate compute and graphics implementations; asynchronous compute is optional and must demonstrate benefit. Adaptive quality is opt-in, bounded and hysteretic; never silently degrade default visual quality. Native blur remains available with extensions disabled.

## 10. Native settings and extension contracts

RFC 004 SHALL expose global and per-output buffering modes, VRR policy, efficiency/balanced/low-latency profiles, direct scanout and overlay preferences, optional fullscreen tearing and adaptive effect quality. Defaults: dynamic triple, automatic VRR, balanced, direct scanout and overlays enabled where supported, tearing and adaptive quality disabled. Unsupported settings must explain why they are unavailable. Persist settings with schema migration and safe recovery. Profiles modify policy, not correctness guarantees.

RFC 003 SHALL expose read-only capabilities and presentation statistics plus permission-controlled policy requests. Extensions cannot own KMS commits, bypass queue bounds, access raw GPU handles or block the render thread. Native animation and material APIs must not require guest callbacks every frame.

## 11. Observability contract (RFC 002)

Instrument frame IDs and causal IDs across input, state changes, damage, scheduling, CPU preparation, GPU submission/completion, KMS commit and presentation. Record per-output refresh, deadline error, missed refreshes, interval distributions, buffer occupancy, queue residence, dropped/superseded work, direct scanout/plane utilization, VRR state, CPU execution versus waits, GPU pass timing and blur costs. Record reason codes for fallback and mode changes.

Use bounded asynchronous collection; no synchronous GPU waits for timestamps. Distinguish input-to-presentation estimates from actual input-to-photon measurements, which require external instrumentation. Expose structured reports and Perfetto traces. Instrumentation hooks belong in RFC 001-A; full collector and benchmark infrastructure belong in RFC 002.

## 12. Validation and acceptance

Test fixed refresh at 60/120/144/240 Hz and higher where available; mixed refresh and scale, multiple outputs, hotplug, suspend/resume, fullscreen transitions, VRR boundaries, GPU saturation, CPU saturation, static idle, cursor movement, window dragging, overview animations, blur-heavy scenes, video and gaming. Include AMD, Intel and NVIDIA where available, hybrid GPUs and GLES fallback. Record unavailable hardware rather than claiming coverage.

Compare double, dynamic triple and fixed triple with identical workloads. Report CPU ms/s, GPU time, p50/p95/p99 presentation intervals and latency estimates, missed deadlines, queue depth, memory and power where measurable. Compare GNOME under equivalent display settings and workload. Verify no busy polling, no unnecessary static frames, no unbounded queues, no premature buffer reuse, correct feedback, no synchronization validation errors and no visible corruption. Test mode changes and failure recovery. Establish regression tolerances from repeated baseline runs rather than inventing universal thresholds.

## 13. Implementation sequence

1. During RFC 001, audit existing scheduling and Smithay facilities; document ownership, capabilities and baseline behavior.
2. Implement buffer lifecycle, bounded admission, explicit synchronization and independent output scheduling.
3. Add deadline prediction, dynamic buffering, direct scanout, plane and VRR policy; validate core correctness before enabling defaults.
4. Integrate GPU-native UI, blur scheduling and instrumentation hooks; preserve GLES compatibility.
5. During RFC 002, complete causal profiling, trace exports and reproducible benchmarks.
6. During RFC 003, expose stable permission-controlled extension contracts.
7. During RFC 004, complete native settings, visual parity, Sanket and Strata Blur integration, and hardware/interaction validation.
8. During RFC 005, conduct the comprehensive measured optimization campaign. Tune margins, buffering heuristics, effects and latency using collected evidence.

Fix correctness and obvious regressions throughout; do not move the comprehensive optimization campaign ahead of parity and design.

## 14. Research and open decisions

Inspect Mutter dynamic triple buffering, KWin render-loop scheduling, Gamescope presentation, Niri per-output scheduling and Smithay DRM infrastructure as references. Verify source revisions, licenses and actual reusable interfaces before porting code. This specification has not audited those implementations or Strata's current source. Exact allocator, buffer pool limits, scheduler estimator, safety margins, shader algorithms and hardware-specific policy remain prototype-driven decisions. Do not invent compatibility results.

**Completion:** native presentation policy is configurable, bounded, observable, correct across supported backends and ready for the subsequent parity and optimization milestones.
