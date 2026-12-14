# RFC 003 — Strata Extension Platform, SDK & Linux Integration

**Status:** Proposed  
**Dependencies:** RFC 001 (Vulkan architecture), RFC 002 (performance observability)  
**Implementation order:** Before feature parity/design; comprehensive optimization follows parity.

## 1. Summary and objectives

Strata shall expose a versioned, Rust-first extension platform capable of replacing entire shell components, introducing new desktop features, modifying window-management policy, and integrating with Linux services. Extensions must use native Strata UI and compositor facilities rather than embedding a browser. The platform shall preserve compositor responsiveness, resource ownership, security boundaries and demand-driven execution.

Success means a developer can implement a different desktop experience without forking Strata, while ordinary extensions remain portable across compatible releases. No JavaScript, TypeScript, HTML/CSS or WebView runtime is required or supported by the official SDK.

## 2. Architecture and execution tiers

| Tier | Implementation | Trust and distribution |
|---|---|---|
| Portable | Rust compiled to WebAssembly components, hosted by Wasmtime | Default third-party format; capability restricted |
| Script | Rune scripting preferred; Rhai alternative | Source-distributed, restricted host bindings |
| External | Versioned Unix socket IPC and D-Bus | Language-independent; authenticated and authorized |
| Native | Rust modules compiled with Strata | Explicitly trusted, build-specific, not a stable Rust ABI |

Use WIT as the canonical portable interface contract, with generated Rust bindings and script adapters. External IPC shall implement equivalent semantics where applicable, not expose internal Rust structs. Use opaque, generation-checked handles and structured errors. Separate extension execution from the compositor process by default; host-owned scene objects and GPU resources remain in the compositor. Native modules are an explicit exception, not a sandbox.

Proposed crates (reconcile with actual repository): `strata-extension-api`, `strata-sdk`, `strata-extension-host`, `strata-extension-wasm`, `strata-extension-script`, `strata-services`, `strata-extension-manager`. Keep runtime dependencies optional and lazily initialized. Do not introduce a second UI renderer or application event loop into the compositor.

## 3. Runtime selection

Use Wasmtime and the Component Model with `wit-bindgen` or equivalent current Rust tooling. Pin supported toolchain and interface versions. Disable ambient WASI capabilities by default; explicitly grant only required host functions. Compile/cache components outside compositor-critical paths, with cache keys including engine version and target capabilities.

Evaluate Rune (rune-rs, unrelated to Anomaly's UI framework) against Rhai. Rune is preferred for Rust-like syntax, pattern matching and async-oriented programming; Rhai is a fallback for simpler embedding and operation limits. Prototype the same panel widget, D-Bus subscription, window rule and cancellation workload in both. Measure cold start, resident memory, idle wakeups, host-call overhead, execution interruption, allocation limits, error diagnostics and reload behavior. Select one runtime only after evidence. Script execution must use the same permissions and isolation as portable components; interpreter limits alone are not a security boundary. No custom language implementation unless both candidates fail and a separate RFC justifies it.

## 4. Public API surface

| Interface | Required capabilities |
|---|---|
| shell | Discover named slots; contribute, decorate, replace, hide and restore components; register alternative overview, panel, dock, launcher, quick settings and notification center |
| ui | Typed widgets, layout, reactive values, menus, dialogs, accessibility semantics, focus, virtualized collections, theme tokens |
| scene | Owned nodes, transforms, clipping, stacking within authorized layers, visibility, damage-aware transactions |
| windows | Enumerate authorized metadata; focus, move, resize, group, minimize, maximize, close, rules and placement policies |
| workspaces | Enumerate, create, switch, reorder and register layout policies |
| displays | Output geometry, scale, refresh, capabilities and authorized configuration transactions |
| input | Keybindings, gestures, hot corners, scoped event handlers and conflict reporting |
| effects | Validated materials, transitions, render-graph effect descriptors and capability discovery |
| motion | Host-owned springs, easing, timelines, cancellation and reduced-motion support |
| theme | Typed design tokens, component variants, scoped overrides and appearance subscriptions |
| search | Async providers, cancellation, result types, actions and ranking hints |
| notifications | Authorized subscriptions, presentation providers, actions and filtering |
| launcher | Desktop entries, application actions, MIME associations and authorized launch requests |
| clipboard | Explicitly permissioned read/write, history and transformations |
| session | Lock state, session lifecycle, authorized power actions |
| system / dbus | Typed service adapters and restricted generic D-Bus access |
| settings / storage | Typed preferences, migrations, private quota-limited storage |
| ipc / network | Authorized external communication, bounded messages and explicit network grants |
| profiler | Per-extension scopes, counters and causal attribution |
| extensions | Lifecycle, dependencies, capabilities and conflict information |

All subscriptions return revocable handles. All mutating calls specify ownership, failure behavior and permission requirements. Avoid per-frame guest callbacks by default. Batch UI updates into atomic transactions with bounded size and validation. Coalesce state changes and deliver snapshots with revisions so clients can recover from dropped events.

## 5. Deep modification and policy model

Provide four mechanisms: contributions to named slots, decorations of public components, exclusive component replacement, and policy providers. Add ordered middleware only at documented extension points. Do not allow monkey-patching arbitrary internal objects. Core shell components should use the same public contracts wherever practical, with privileged security surfaces kept separate.

Define deterministic ordering, priorities and conflict resolution. Exclusive providers require user selection; disabling a provider restores the built-in implementation. Policies such as tiling and placement consume immutable snapshots and return validated proposals. Never wait indefinitely for a guest on an input or frame deadline; use cached decisions or a safe default. Apply transactions at compositor-safe boundaries and reject stale revisions. Lock screen, authentication prompts and secure input paths cannot be replaced by ordinary extensions.

## 6. Linux service integration

Implement shared asynchronous service adapters using `zbus` and `zvariant` for D-Bus, and appropriate native bindings for PipeWire and other non-D-Bus protocols. Isolate service I/O from compositor-critical threads; bridge notifications through Calloop or the existing event mechanism. Reuse connections and deduplicate subscriptions subject to authorization. Prefer signals over polling, handle service restarts and owner changes, and expose unavailable-service states.

| Service | API scope |
|---|---|
| NetworkManager / ModemManager | Network, VPN and cellular state; authorized connection actions |
| BlueZ | Bluetooth discovery and device management |
| PipeWire / WirePlumber | Audio graph, volume, routing and authorized media integration |
| UPower / power-profiles-daemon | Battery and power profiles |
| systemd-logind / user systemd | Session lifecycle and authorized unit operations |
| MPRIS | Player metadata and controls |
| UDisks2 | Removable storage and authorized mounting |
| AccountsService / GeoClue | User metadata and consent-controlled location |
| XDG portals | Desktop integration, file selection and consent-mediated capture |
| Secret Service | Scoped credential access; never expose secrets to logs |
| StatusNotifierItem / notifications | Tray and desktop notification interoperability |
| XDG desktop entries / MIME | Application discovery, launching and associations |
| GSettings / dconf | Optional compatibility adapter |
| Polkit | Existing system authorization, never bypassed by Strata |

Generic D-Bus API: asynchronous method calls, property reads/writes, signal subscriptions, introspection and authorized object/service registration. Permissions must constrain bus, destination, object path, interface, member and operation; validate sender ownership and returned data. Do not expose arbitrary file descriptors or broad system bus access to untrusted guests. Use cancellation, deadlines, bounded queues and explicit errors. Service adapters must not silently grant additional authority beyond generic access policy.

## 7. Native UI, graphics and reactive state

Reuse RFC 001's GPUI-inspired entity/invalidation architecture and Rune-inspired primitives. Guests submit typed UI descriptions and incremental patches; host retains node identities, layout caches, text shaping, glyph atlases, scene graph and GPU resources. Provide stable keys, typed signals, event subscriptions and accessibility metadata. Host-owned animations run without guest wakeups. Hidden nodes must not trigger unnecessary layout or rendering. Support per-output scaling, localization, keyboard navigation and reduced motion.

Expose validated effect graphs, materials, custom shader assets, window transitions, wallpaper effects and bounded compute operations. No raw Vulkan handles or arbitrary command buffers for untrusted extensions. Validate shader interfaces, resource access, dimensions, dispatch sizes and capability requirements; enforce quotas and disable problematic effects. Shader validation alone cannot guarantee bounded GPU execution. Keep custom shader execution opt-in and provide recovery paths. Vulkan-specific extensions declare requirements and optional GLES alternatives. Preserve direct scanout when effects do not require composition.

## 7A. Native Sanket and Strata Blur contracts

Sanket and Blur My Shell-inspired functionality are mandatory native features, not bundled extensions. RFC 003 establishes their public contracts; RFC 004 completes their implementation. Audit the actual Sanket source and inventory every feature, setting and interaction before assigning ownership. Integrate these into the relevant native shell components rather than preserving an extension wrapper. Do not assume a feature inventory from the name alone.

Expose native components through stable slot identifiers, typed settings, capability discovery, contribution points and reversible replacement transactions. Built-in providers must remain available as fallbacks without loading Wasmtime or the scripting VM. Native components may use internal Rust services directly while sharing public contract semantics; do not force IPC or serialization on built-ins.

Define a native `strata-blur` subsystem contract for backdrop and surface materials, scoped configuration, masks, tint, saturation, brightness, noise, quality and application rules. The compositor owns effect resources, damage expansion, cache lifetime and scheduling. Extensions may configure authorized materials or contribute validated effects; they must not own the default blur pipeline or bypass resource limits. Expose backend capabilities and explicit unsupported-feature errors. Keep secure surfaces under native policy.

The reference material extension must exercise native blur configuration and an additional custom effect, not reimplement Blur My Shell. Add tests with all extension runtimes disabled, provider replacement and restoration, settings persistence, and extension crash recovery. RFC 003 may use minimal native implementations to validate contracts; RFC 004 delivers full native feature and visual parity. Do not freeze unstable internal renderer details into the public ABI.

## 8. SDK and developer experience

Provide a Rust `strata-sdk` crate with typed handles, builders, subscriptions, lifecycle helpers and optional procedural macros. Generate bindings from WIT; avoid requiring developers to manually serialize messages. Provide equivalent script bindings for the selected VM. Document examples and API stability levels. Illustrative Rust API (not existing code):

```rust
use strata_sdk::prelude::*;

#[strata::extension]
struct Panel;

impl Extension for Panel {
    fn activate(&mut self, ctx: &mut Context) -> Result<()> {
        ctx.shell().replace(Slot::Panel, |ui| {
            ui.row()
                .child(ui.workspace_switcher())
                .child(ui.spacer())
                .child(ui.media_controls())
                .child(ui.clock())
        })?;
        Ok(())
    }
}
```

Provide `stratactl extension new`, `build`, `dev`, `validate`, `install`, `enable`, `disable`, `inspect`, `profile`, `package`, `remove` and `rollback`. Support transactional hot reload, diagnostics with source locations, a mock host for unit tests, headless UI screenshots, and integration tests against a nested compositor. Developer inspector shall expose scene nodes, reactive dependencies, extension logs, permissions, service activity and profiler traces. Development mode must not silently weaken production permissions.

## 9. Packaging, lifecycle and compatibility

Use a `.strataext` archive with TOML manifest, component or script entry, settings schema, assets, locales, license and optional signature metadata. Validate archive paths, sizes, dependency graphs and hashes before extraction. Install atomically. Support enable/disable, upgrade, rollback, settings migration, safe mode and quarantine. Signatures establish provenance, not trustworthiness; registry/publishing infrastructure can follow the local platform.

```toml
[extension]
id = "org.example.panel"
version = "1.0.0"
api = "^1.0"
runtime = "wasm-component"
entry = "extension.wasm"

[permissions]
shell = ["panel.replace"]
windows = ["read"]
input = ["keybindings.register"]

[[permissions.dbus]]
bus = "system"
destination = "org.freedesktop.UPower"
interface = "org.freedesktop.UPower.Device"
operations = ["property.read", "signal.subscribe"]

[resources]
memory_mb = 32
background = false
```

Manifest syntax is proposed. Host policy clamps requested quotas. Permissions are user-approved and revocable; upgrades requesting new permissions require approval. On disable, crash or reload, cancel tasks and release nodes, subscriptions, keybindings, timers, GPU resources and service registrations. Use versioned settings migration and retain a rollback path. Stable API uses semantic versioning and compatibility tests; experimental API is explicitly marked; internal/native API is build-specific. Provide capability discovery and deprecation periods.

## 10. Security and reliability

Use separate extension host processes or equivalent demonstrably strong isolation; a shared host may be acceptable only with documented fault and resource isolation. Apply OS sandboxing where feasible, restrict filesystem/network access, authenticate IPC peers, and bind capabilities to extension identity. External processes are not automatically sandboxed by IPC authorization. Use bounded message decoding, validated handles, resource quotas, Wasmtime fuel/epoch interruption as appropriate, cancellation and watchdogs. Host calls must also be bounded; guest instruction limits cannot stop a blocking host function. Prevent extension code from executing on the render thread. Restrict global input, screen capture, clipboard, window metadata and session actions as sensitive capabilities. Never expose secure surfaces to untrusted extensions. Maintain a recovery shortcut and startup safe mode independent of extensions.

## 11. Performance observability

Integrate RFC 002 scopes and causal IDs across IPC and runtime boundaries. Attribute guest CPU time, host-call CPU time, wakeups, allocations, memory, queue depth, layout invalidations, frame requests, GPU work and dropped events to extension IDs. Separate CPU execution from blocked wall time and avoid double-counting nested scopes. Export machine-readable reports and Perfetto traces. No mandatory polling or per-frame guest execution. Batch transactions, cache immutable assets, coalesce subscriptions and suspend inactive work. Measure disabled, enabled-idle and active extension overhead against the same Strata build. Establish quantitative budgets after baseline measurement; do not invent performance claims. Extensive optimization remains scheduled after the parity/design milestone.

## 12. Reference extensions and acceptance tests

| Reference implementation | Required validation |
|---|---|
| Combined panel/dock | Full component replacement, conflict handling, restoration |
| Tiling manager | Policy hooks, window rules, multi-output behavior |
| Custom overview | Deep scene and shell modification |
| Blur/material extension | Validated effects, damage and backend fallback |
| Clipboard manager | Sensitive permissions, storage and revocation |
| Media/audio controls | MPRIS, PipeWire, shared subscriptions |
| System monitor | Reactive widgets, bounded update frequency |
| Search provider | Cancellation, asynchronous results |
| Animated wallpaper | GPU quotas, visibility and idle behavior |
| Linux integration extension | D-Bus calls/signals, service restart and denied permissions |

Test malformed packages, invalid handles, permission escalation, infinite loops, memory exhaustion, IPC floods, service loss, host crashes, failed reloads, incompatible API versions, conflicting providers and repeated enable/disable. Verify no leaked subscriptions or resources. Exercise Vulkan and GLES, multi-monitor, fractional scaling, accessibility and lock/unlock. Require at least one Rust WASM extension and one script extension (if runtime accepted) using the same public API semantics. Test that no-extension sessions incur no recurring extension wakeups and that a failed extension cannot freeze the compositor.

## 13. Implementation roadmap

1. **Audit and contracts:** inspect post-RFC-001/002 architecture; inventory extension points and privileged boundaries; define WIT interfaces, threat model and lifecycle.
2. **Host and lifecycle:** implement isolated execution, permissions, IPC, package management, cancellation, cleanup and recovery.
3. **Rust SDK:** build WASM component tooling, generated bindings, test host and sample extensions.
4. **Shell and policy APIs:** implement slots, replacements, window/workspace policies, native reactive UI and transactional updates; migrate representative built-ins to public contracts.
5. **Linux services:** implement shared service adapters and restricted generic D-Bus API, with authorization and service restart handling.
6. **Script runtime:** prototype Rune and Rhai; select one only if it meets isolation, usability and overhead requirements.
7. **Graphics extensions:** integrate validated materials, effects, motion and backend capability discovery.
8. **Developer tools and observability:** inspector, hot reload, diagnostics, per-extension profiler attribution and regression workloads.
9. **Validation:** implement reference extensions, security and compatibility tests, document stable versus experimental interfaces.

Each phase must have reproducible tests and an explicit acceptance report. Do not claim API parity from stub interfaces. Preserve existing shell behavior and avoid large speculative abstractions. Record decisions and source revisions for dependencies; verify licenses before copying code.

## 14. Completion and non-goals

RFC 003 is complete when the reference extensions demonstrate deep shell modification without private patches, permission-controlled Linux integration, safe lifecycle and recovery, native UI, backend-aware effects and attributable performance costs. Document unsupported features and remaining risks. Do not promise arbitrary GNOME extension compatibility, a stable native Rust ABI, unrestricted GPU access or a public extension marketplace in this milestone.

Proceed next to RFC 004 (feature parity, native Sanket, Strata Blur and design refinement), then a comprehensive profiling-driven optimization campaign. Fix correctness and obvious regressions during implementation, but do not reorder the agreed milestones.

## 15. Open decisions and source references

Exact runtime versions, IPC encoding, process isolation granularity, quota defaults, shader validation policy and Rune versus Rhai remain subject to implementation prototypes. This RFC is a design specification, not a source audit or benchmark result.

Upstream references for implementation review: https://github.com/bytecodealliance/wasmtime ; https://component-model.bytecodealliance.org/ ; https://github.com/rune-rs/rune ; https://github.com/rhaiscript/rhai ; https://github.com/dbus2/zbus ; https://github.com/Smithay/smithay ; https://github.com/Smithay/calloop ; https://flatpak.github.io/xdg-desktop-portal/ . Verify current APIs and licenses at implementation time.
