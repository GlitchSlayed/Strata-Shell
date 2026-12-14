# RFC 002 — Integrated Performance Observability & Optimization

**Status:** Proposed  
**Dependency:** RFC 001 — Vulkan Architecture & Migration  
**Scope:** Entire Strata desktop session, including Vulkan and optional GLES backends

## 1. Objective

Build a permanent, low-overhead, runtime-configurable profiler that enables coding agents to independently discover, explain, prioritize and verify CPU optimization opportunities. Target CPU consumption below GNOME Shell for equivalent workloads, without sacrificing responsiveness, visual fidelity, correctness or compatibility. This is a target, not a measured result.

Execute this RFC after RFC 001. Do not reorder or block the Vulkan migration on implementation of this profiler. Audit the resulting architecture before selecting concrete integration points.

## 2. Architecture

Create a `strata-profiler` crate, a benchmark harness and a `stratactl profile` interface. Reuse existing IPC and crate boundaries where practical. Separate instrumentation, collection, analysis and export. Use static scope IDs, bounded thread-local buffers, deferred aggregation, monotonic timestamps and explicit cross-thread causal IDs. Never synchronously write traces to disk from a hot path. Report dropped events and incomplete captures.

Provide independently selectable modes: off, counters, scoped timing, causal tracing, CPU sampling, allocation/lock diagnostics, GPU timing and deep capture. Runtime selection applies to instrumentation compiled into the build; a production feature may compile instrumentation out entirely. Measure overhead of each mode against an uninstrumented build.

Prefer tracing-compatible instrumentation, Linux perf for independent sampling, Perfetto-compatible traces, serde JSON and histogram-based distributions. Avoid mandatory dependencies on multiple competing profiling runtimes.

## 3. Instrumentation coverage

| Domain | Required observations |
|---|---|
| Calloop | Dispatch, ready sources, timers, sleep, wakeup causes, callback duration |
| Wayland | Client commits, protocol dispatch, buffer imports, callbacks, client-induced work |
| DRM/KMS | Atomic commits, page flips, output scheduling, scanout eligibility and rejection reasons |
| Reactive UI | Entity changes, subscriptions, invalidation fanout, rebuilds, unchanged updates |
| Layout | Taffy calls, dirty subtrees, constraints, cache hits, redundant calculations |
| Text | Shaping, glyph rasterization, atlas uploads, cache misses |
| Scene | Traversal, visibility, occlusion, damage area, dirty nodes, cache reuse |
| Motion | Active and settled springs, hidden animations, tick scheduling |
| Render preparation | Extraction, batching, instance uploads, command recording, pipeline creation |
| Vulkan | Queue submission, barriers, resource lifetime, descriptor updates, GPU timestamps |
| GLES | Draw preparation, state changes, timer queries where supported |
| Synchronization | Lock contention, channel latency, fence waits, blocked threads |
| Memory | Allocation counts and bytes, cache growth, resource retention |
| Services | D-Bus, IPC, polling, notifications, background tasks and helper processes |

Record invocation counts, inclusive and exclusive wall time, and thread CPU time where supported. Do not confuse wall time, blocked time, GPU time and CPU execution time. Attribute nested work without double counting. Sampling must also cover uninstrumented dependencies and native driver calls.

## 4. Causal observability

Propagate causal IDs from input, timers, client commits and service events through state mutations, invalidation, frame requests, render preparation, submission and presentation. Support fan-in, coalesced requests and asynchronous work. Record frame IDs, output IDs, stable entity IDs, reason enums and source locations. Avoid capturing sensitive window titles, clipboard contents, typed text or raw input payloads by default.

For each frame request, record whether it was coalesced, canceled, executed, or presented, and whether visible damage or protocol obligations justified it. Record old and new damage bounds and reasons for full repaint. Distinguish genuinely redundant work from required frame callbacks, cursor updates, presentation obligations and synchronization.

Example investigation: a clock timer triggers panel invalidation, which unexpectedly rebuilds unrelated widgets, reshapes unchanged text and requests a full-output repaint. The report must identify the originating timer, invalidation fanout, CPU cost, responsible source and representative call stacks. This is an illustrative failure mode, not a confirmed Strata defect.

## 5. Idle diagnostics

Explain recurring activity in a static desktop and after opening or closing shell components. Track wakeups per second by source, timer deadlines and recurrence, animation settlement, hidden widget updates, no-damage frame requests, client commits, thread runnable time and background service activity. Distinguish application-induced work from compositor-induced work.

Detect candidates for unnecessary work using evidence: unchanged inputs followed by recomputation, invisible nodes requesting redraws, settled animations scheduling ticks, repeated failed cache lookups, broad invalidation, and busy polling. Do not automatically classify every recurring event as a defect.

## 6. Proposed CLI

```sh
stratactl profile capture --duration 60s --mode scoped
stratactl profile capture --duration 120s --focus idle,wakeups,timers
stratactl profile capture --duration 30s --focus ui,layout,text,invalidation
stratactl profile capture --duration 30s --mode deep --gpu
stratactl profile report --format json
stratactl profile export --format perfetto
stratactl profile compare baseline.json candidate.json
stratactl benchmark run --suite desktop
```

These are proposed commands. Adapt to the existing CLI conventions. Restrict control to the local session owner, enforce bounded capture sizes and durations, and support cancellation and clean shutdown. Export outside critical rendering paths.

## 7. Agent-readable reports

Produce a versioned JSON schema and concise Markdown summary alongside raw traces. Include build commit, backend, driver, hardware, workload, output configuration, capture mode, duration, clock units, dropped events, sample counts and profiler overhead.

Rank findings by exclusive CPU cost, invocation frequency, causal evidence, confidence and optimization potential. Include source file and line, stable scope ID, representative call stacks, trigger distribution, cache statistics, affected outputs and trace references. Separate measured costs from estimated savings; avoid summing overlapping opportunities. Report unattributed CPU time and sampling uncertainty. Provide top-N summaries and drill-down by scope, thread, frame, event source and time range so agents need not ingest entire traces.

## 8. Reproducible benchmark suite

| Workload | Suggested duration |
|---|---:|
| Clean desktop idle | 120 s |
| Idle after overview, dock and quick settings interaction | 120 s each |
| Static windows and hidden animated client | 120 s each |
| Mouse movement, dragging and resizing | 30 s each |
| Overview, workspace transitions and app grid scrolling | 30 s each |
| Video playback and fullscreen direct scanout | 60 s each |
| Multi-monitor and mixed refresh rates | 120 s |
| Extended idle soak | 30 min |

Compare GNOME Shell, Strata Vulkan and Strata GLES under equivalent hardware, applications, output resolution, refresh, scaling, visual effects and power settings. Use deterministic input sequences where possible. Record cold and warm runs separately, repeat trials, report median and dispersion, and control thermal conditions. Use external perf measurements for fair cross-compositor comparisons. Measure both compositor process and total session CPU so moving work to helpers cannot disguise costs.

Metrics: CPU seconds per wall second (100% = one logical CPU), CPU ms per presented frame, per-thread CPU time, wakeups, context switches, P50/P95/P99 frame times, missed deadlines, input-to-presentation latency where measurable, allocation rate, RSS/PSS, GPU timing and power where supported. Separate idle metrics from active frame metrics. Mark unavailable metrics explicitly.

## 9. Implementation phases

1. **Inventory:** inspect post-RFC-001 architecture; enumerate threads, timers, event sources, frame paths, services and existing diagnostics. Establish external CPU baselines.
2. **Core:** implement bounded collection, static scopes, counters, runtime filtering, capture lifecycle and overhead tests.
3. **Causality:** instrument event loop, UI invalidation, animations, frame requests and cross-thread handoffs; implement idle reports.
4. **Deep diagnostics:** integrate native CPU sampling, optional allocation and lock tracing, asynchronous GPU queries and presentation correlation. Never wait for GPU completion solely to read profiling data.
5. **Agent tooling:** implement CLI, schema, ranked findings, trace exports, comparisons and drill-down.
6. **Benchmarking:** implement reproducible workloads, GNOME comparisons and backend-specific baselines. Record unsupported scenarios rather than silently skipping them.
7. **Optimization campaign:** identify highest-impact avoidable work, implement isolated fixes, validate and repeat. Prioritize elimination, caching and batching before parallelization or micro-optimization.
8. **Regression prevention:** retain benchmark history and automated correctness/performance checks. Establish thresholds from observed variance rather than arbitrary single-run percentages.

## 10. Agent workflow

For each optimization, capture baseline, inspect causal chains and independent sampling, identify a hypothesis and quantify its potential, implement a reviewable change, run correctness tests, repeat identical workloads and compare results. Preserve only changes whose measured benefits justify complexity and do not introduce unacceptable regressions. Record rejected hypotheses and remaining optimization surface. Never present hypothetical savings as achieved gains.

## 11. Acceptance criteria

- An agent unfamiliar with Strata can identify the major CPU consumers and trace unexpected idle activity to specific sources.
- Reports distinguish CPU execution from waiting, necessary work from redundancy candidates, and compositor work from client activity.
- Instrumentation supports Vulkan and GLES without forcing identical backend internals.
- Capture buffers are bounded; export is asynchronous; dropped events are visible; disabled overhead is measured and negligible relative to benchmark noise.
- Profiling does not introduce GPU stalls, busy polling, or material frame-latency regressions.
- Comparable GNOME and Strata baselines exist with reproducible workload definitions and documented limitations.
- Static desktop rendering, settled animation ticks, unchanged layout/text work and hidden UI updates are minimized subject to correctness and protocol requirements.
- Optimization reports contain sufficient evidence, source locations and before/after measurements for independent review.

## 12. Scope and decisions

This RFC is a specification, not an implementation or source audit. Crate names, CLI syntax, library choices and workload durations are proposed defaults. Reconcile them with the actual post-migration code. GNOME CPU parity is an optimization goal, not a prerequisite for RFC 001 or a guaranteed outcome of instrumentation. Hardware, driver and permission limitations must be documented in reports.
