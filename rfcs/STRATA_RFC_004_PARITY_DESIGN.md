# RFC 004 — Strata Feature Parity, Native Components & Design

**Status:** Proposed  
**Dependencies:** RFC 001 (architecture), RFC 002 (observability), RFC 003 (extension platform)  
**Successor:** RFC 005 (comprehensive optimization)

## 1. Purpose and scope

Deliver a complete, cohesive GNOME-inspired desktop shell on the modernized Strata architecture. Close functional, visual and interaction gaps before the dedicated optimization campaign. Sanket functionality and Blur My Shell-inspired capabilities are native product features, not required extensions. Preserve the existing Strata identity and typed, CSS-free native UI; do not introduce a browser or JavaScript runtime.

Use the installed GNOME Shell version and the existing Strata implementation as reproducible references. Parity means equivalent user outcomes, not mandatory pixel-identical replication or support for GNOME's private APIs. Record intentional deviations and unsupported features. Do not silently remove existing functionality to simplify the rewrite.

## 2. Mandatory discovery and parity ledger

Before modifying code, inspect the current repository, RFC implementation reports, settings schemas, screenshots and existing Sanket implementation. Record source revisions and licenses. Identify the exact Sanket project and Blur My Shell reference version; if unavailable, mark the affected requirements blocked rather than guessing or claiming parity.

Maintain a machine-readable ledger with feature ID, reference behavior, current behavior, owning component, priority, backend requirements, test, screenshot or trace evidence, status and intentional deviation rationale. Classify each as missing, partial, incorrect, complete, intentionally different or blocked. Capture baseline screenshots and interaction recordings on equivalent displays and themes. Prioritize broken workflows over cosmetic differences, but finish both before sign-off.

## 3. Functional parity matrix

| Area | Required audit and implementation |
|---|---|
| Panel and indicators | Clock/calendar, status, menus, notifications, tray policy, per-output behavior |
| Overview | Live window previews, workspace navigation, search, application grid, drag and drop, keyboard and gesture entry/exit |
| Dock | Favorites, running indicators, grouping, launch actions, context menus, positioning, autohide and intelligent hide |
| Launcher/search | Desktop entries, icons, ranking, async providers, cancellation, keyboard navigation, application actions |
| Quick settings | Network, Bluetooth, audio, brightness, power profiles, accessibility, session actions and unavailable-service states |
| Notifications | Actions, persistence policy, grouping, do-not-disturb, history, lock-screen privacy |
| Windows | Focus, stacking, move/resize, snapping, tiling, maximize, fullscreen, minimize, rules, transient/modal behavior |
| Workspaces | Dynamic/static policies, switching, moving windows, overview interactions, per-output policy |
| Input | Keybindings, gestures, touch, scroll, repeat, keyboard layouts, IME, focus and pointer constraints |
| Displays | Hotplug, scale, rotation, mixed refresh, fractional scaling, mirroring where supported, output recovery |
| Session | Lock/unlock, idle inhibition, suspend/resume, logout, shutdown, authentication and recovery |
| Desktop integration | Portals, screen sharing, screenshots, clipboard, drag/drop, XWayland, tray, media controls |
| Accessibility | Semantic tree, keyboard-only workflows, screen-reader integration, contrast, reduced motion, text scaling |
| Settings | Native discoverable controls, persistence, reset, migration, validation and live updates |

Audit relevant Wayland protocols and Linux service integration against actual client requirements; use Smithay implementations where available. Test native Wayland and XWayland applications, popups, input methods, clipboard ownership, activation and screen capture. Never weaken lock-screen or portal authorization to obtain apparent parity. Record unsupported hardware/protocol features explicitly.

## 4. Native Sanket integration

Inventory Sanket features, preferences, assets, dependencies and interaction states from its actual source. Map each item to a native Strata component or service. Preserve functionality, user settings and intended visual behavior; adapt to Strata's design tokens and retained reactive UI. No mandatory extension runtime, WASM guest, script VM or external extension package may be required.

Use native Rust components under the appropriate shell ownership boundaries. Avoid a separate Sanket crate unless the source audit demonstrates a coherent reusable subsystem. Replace duplicated service subscriptions with RFC 003 shared services. Preserve stable component identities, scoped invalidation, accessibility semantics and host-owned animations. Migrate legacy settings transactionally where applicable, with rollback and documented defaults.

Expose supported configuration and contribution points through RFC 003; built-ins may use internal native APIs without IPC overhead. Test all inventoried features with extensions disabled and verify restoration after a third-party replacement is removed. Include an explicit feature-by-feature Sanket acceptance report. Do not copy upstream assets or code without license review.

## 5. Native Strata Blur

Implement `strata-blur` (crate or equivalent cohesive module) as a compositor-owned effects subsystem integrated with the RFC 001 render graph. Blur My Shell is a behavioral reference, not a runtime dependency. Audit its actual supported features and settings and document intentional differences.

### 5.1 Feature contract

Support wallpaper/static blur, live backdrop blur, authorized surface/window blur, panel, dock, overview, app grid, quick settings, notifications, popups and lock-screen backgrounds. Provide per-component and per-output controls, application rules/exclusions, intensity/radius, tint, saturation, brightness, noise, rounded masks, opacity and quality presets. Distinguish static wallpaper sampling from dynamic scene sampling. Define effect stacking, coordinate spaces, sampling boundaries, alpha semantics and color-space behavior. Secure surfaces must never sample protected content or leak previous session images.

### 5.2 Rendering architecture

- Vulkan primary: evaluate separable Gaussian and downsample/upsample algorithms (including dual Kawase) with compute or graphics passes selected by measured cost and quality. Do not require compute where graphics is faster.
- GLES fallback: implement equivalent material semantics using supported framebuffer/fragment passes; document quality or capability differences. Do not silently disable core appearance settings.
- Render graph: declare input/output dependencies, resource lifetimes, barriers and damage regions. Avoid unnecessary copies, readbacks, full-output passes and queue-wide waits.
- Cache: key by output, scale, color space, source revision, sampling region, radius, quality and other relevant material parameters. Share compatible blur intermediates only when sampling semantics match. Bound memory and retire resources safely.
- Damage: expand source damage by the effective filter footprint across all passes; account for transforms, clipping, moving windows and old/new bounds. Validate partial updates against full redraw reference images.
- Scheduling: skip hidden effects, reuse static results, and request frames only for visible changes. Preserve direct scanout where no visible effect requires composition. Never sample stale or protected buffers.
- Multi-output: handle fractional scale, rotation, mixed refresh, hotplug, HDR/color management where supported, and GPU/device loss without leaking resources.

### 5.3 Settings and extension interoperability

Provide a native appearance page with live preview, per-component enablement, material presets, rules, reset and accessible controls. Persist typed settings with migrations. Expose RFC 003 material handles and authorized configuration APIs; extensions may contribute validated effects but cannot replace security policy or take ownership of native GPU resources. Native blur must work with extension hosts stopped.

### 5.4 Validation and observability

Use RFC 002 scopes for CPU preparation, GPU pass timings, cache hit/miss, allocated bytes, processed pixels, damage area, invalidation cause and skipped passes. Compare static and dynamic scenes, overlapping materials, moving windows, fractional scaling, multiple outputs, lock/unlock and direct scanout. Use image tolerances appropriate to backend differences; test for edge seams, halos, stale content and incorrect clipping. Static blur must cause no independent recurring frames or wakeups. Comprehensive algorithm tuning is reserved for RFC 005.

## 6. Design system and visual overhaul

Create a coherent native token system for color, typography, spacing, radii, elevation, borders, opacity, material and motion. Use typed component variants and semantic tokens rather than hardcoded values or CSS. Maintain light/dark themes, accent color, high contrast, reduced motion and scaling. Preserve Strata's design identity while using GNOME/Libadwaita as interaction and visual references.

Audit every shell surface for hierarchy, alignment, padding, icon sizing, typography, hover/pressed/focus/disabled states, empty/loading/error states, clipping and overflow. Build reusable primitives for buttons, toggles, sliders, menus, popovers, cards, lists, dialogs, tooltips and indicators. Avoid divergent implementations of the same control. Provide a component gallery with screenshots across themes and scales. Ensure localization, long labels, right-to-left layouts where supported and keyboard navigation.

## 7. Motion and interaction

Use RFC 001 host-owned motion primitives for interruptible transitions, consistent spring/easing tokens and gesture-driven progress. Cover overview, workspace switching, window transitions, dock reveal, menus, notifications and quick settings. Retarget animations from current state, handle cancellation and rapid repeated input, and stop scheduling when settled. Reduced-motion mode must preserve functionality. Avoid hidden animations and per-frame extension callbacks. Test interaction state machines, focus restoration and input during transitions.

## 8. Native services and settings

Reuse RFC 003 shared Linux adapters for D-Bus, NetworkManager, BlueZ, PipeWire/WirePlumber, UPower, MPRIS, logind and other available services. Use asynchronous requests, signal subscriptions, cancellation and service restart recovery. Display unavailable or denied states rather than fabricated values. Keep privileged operations subject to Polkit and portal consent. Ensure native shell services work independently of extension hosts. Provide typed settings, live application, migration, defaults and rollback; avoid duplicate settings sources and unnecessary polling.

## 9. Extension API validation through built-ins

Exercise stable slots, contribution points, policy providers, material configuration and native widget contracts in real shell workflows. Built-in providers must be restored after disable, crash or conflicting replacement. Use native fast paths where appropriate; do not route core shell work through guest serialization. Record API gaps discovered during parity and resolve them through versioned additions, not private monkey-patching. Validate reference extensions from RFC 003 against the finished shell. Keep secure surfaces outside ordinary replacement APIs.

## 10. Testing and performance guardrails

Run unit tests for state machines, settings migration, damage and material math; nested compositor integration tests for windows, input, services and extension lifecycle; headless visual tests for components and effects; and real hardware tests for DRM/KMS, suspend, hotplug and GPU interoperability. Test Vulkan and GLES on available AMD, Intel and NVIDIA hardware; mark untested combinations explicitly. Include mixed DPI, mixed refresh, multiple monitors, long labels, reduced motion, keyboard-only navigation and service failure.

Capture RFC 002 baseline and post-change traces for each major phase. Track CPU time, wakeups, frame requests, frame latency, memory, GPU timing and extension attribution. Fix obvious regressions, leaks, continuous polling, correctness failures and architectural violations immediately. Do not turn this milestone into the full optimization campaign or claim GNOME performance superiority without measurements. Keep reproducible workload scripts and comparison metadata for RFC 005.

## 11. Implementation sequence

| Phase | Deliverable and exit gate |
|---|---|
| 4.1 | Source audit, parity ledger, reference screenshots and baseline traces |
| 4.2 | Shared native component and settings foundations; design tokens and component gallery |
| 4.3 | Native Sanket integration; inventory complete and extension-disabled tests pass |
| 4.4 | Strata Blur engine, native controls, Vulkan/GLES validation and damage correctness |
| 4.5 | Shell workflows: panel, dock, overview, launcher, notifications, quick settings |
| 4.6 | Window management, Wayland/Linux integration, displays, session and accessibility |
| 4.7 | Visual and motion polish, interaction edge cases, extension interoperability |
| 4.8 | Full parity audit, regression suite, hardware validation and RFC 005 handoff |

Phases may overlap where dependencies permit, but each must produce reviewable changes and evidence. Keep the desktop usable throughout. Do not replace working components wholesale without a migration and rollback plan.

## 12. Completion criteria and handoff

- Every parity ledger item has evidence or an explicit approved deviation/blocker; no hidden stubs or fake service data.
- Sanket inventory is implemented natively and verified with extension runtimes disabled.
- Strata Blur is native, configurable, damage-aware, backend-compatible and instrumented; static effects do not independently schedule frames.
- Core workflows are usable, visually consistent, accessible and robust across tested outputs and sessions.
- Extension APIs remain functional, with built-in fallback and recovery verified.
- Correctness tests and visual baselines pass; hardware gaps and known defects are documented.
- Deliver a post-parity profiling baseline, ranked observed bottlenecks, trace references, reproducible benchmark commands and remaining optimization hypotheses to RFC 005. Do not conflate hypotheses with measured savings.

## 13. Open decisions and non-goals

Exact Sanket feature mapping, reference GNOME version, blur algorithms, quality defaults, hardware coverage and component boundaries require source inspection and prototypes. This RFC does not assert that those audits have already happened. Full GNOME extension binary/source compatibility, arbitrary private API replication, and exhaustive performance tuning are not goals. RFC 005 follows this milestone and owns the comprehensive CPU/GPU/memory/power optimization campaign.
