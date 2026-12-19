# RFC 006 — Persistent Strata Compositor for Login, Desktop and Lock

**Status:** Proposed  
**Scope:** Native systemd-based Strata, initially one local graphical seat on Fedora  
**Related:** [RFC 001](STRATA_VULKAN_RFC.md), [RFC 001A](STRATA_RFC_001A_PRESENTATION.md), [RFC 004](STRATA_RFC_004_PARITY_DESIGN.md), [lock-screen issue](https://github.com/GlitchSlayed/Strata-Shell/issues/12)

## 1. Decision

Run **one persistent Strata compositor process** for the supported local seat. At boot it presents **StrataAuth in login mode**. Once the account is authenticated and the user session is ready, the **same compositor PID** enters the full **Strata Shell desktop**. On lock or sleep it presents **StrataAuth in lock mode** and returns to the same desktop and authenticated user session after unlock. On logout it returns to login mode in the same compositor after clearing the old session. There is no separate graphical display manager or second Strata compositor for this path. Merely sharing a binary or theme across two compositor instances is not the goal.

A small headless helper may perform PAM and logind operations. The authenticated OS user session starts only after login succeeds; the pre-login greeter does not already belong to that user, use their bus or read their home. Lock and ordinary suspend preserve the authenticated desktop session. Keep the compositor and all UI **non-root**. This is a proposed design, not an implementation or a reason to skip existing RFC gates. Nested development remains isolated from the host login, device ownership and environment; default renderer selection is unchanged.

## 2. Why persist the compositor?

One scene owner retains the display mode, input path and renderer across Strata-owned transitions, which avoids a second compositor startup and native display handoff at login. The lock screen can be a true compositor mode instead of a normal application overlay. The cost is a larger compositor trust boundary: session data, clients and graphics work cannot outlive the identity or lock state that authorized them.

Using a conventional display manager and two processes is a useful test and recovery baseline, not a way of satisfying this RFC. Do not run the graphical compositor as root, change the UID of a privileged GUI in place, use fullscreen overlays for locking, or weaken SELinux, polkit, DRM or input-device permissions to keep the PID.

## 3. Process and session boundaries

| Component | Responsibility | Exclusions |
| --- | --- | --- |
| Persistent Strata compositor | Seat-constrained rendering/input, mode state, private authentication surfaces, Wayland client admission, secure presentation and capture policy | No root GUI, arbitrary privileged IPC, user keyring ownership or unrestricted home/bus access |
| StrataAuth login and lock modes | Authentication conversation UI, secure feedback and accessibility | Not the OS authentication authority; no transition based on a stale or unauthenticated reply |
| Headless authorization helper | Distro PAM login/account/credential/session lifecycle and separately scoped unlock for the existing user; explicit result binding to UID, seat, session and generation | No rendering, general command execution, user-supplied privileged parameters or logging of secret material |
| Authenticated user session | User manager, app launch, per-UID runtime directory and bus, portals, settings and secrets | No greeter/lock authority or control of another user's clients |
| logind and native seat adapter | Session activation and constrained device acquire, pause, resume and release | Device access is not authentication, and a locked hint is not proof of secure presentation |

Use private or kernel-credential-checked IPC, per-session capabilities and generation-bound requests. Install the normal Wayland listener and portal bridge only for the authenticated user session; revoke both at teardown. Give the auth UI a separate restricted connection or trusted in-process interface. Reject stale credentials, connections, auth success, input, render and capture callbacks after a boundary transition. Advertised app IDs and socket names are not authority; same-UID app access does not confer lock/unlock authority. No passwords in logs, process environment, CLI arguments, shared caches, clipboard, or telemetry. Greeter and lock modes do not load arbitrary user extensions, private wallpaper or other unreviewed content.

[oo7](https://github.com/linux-credentials/oo7) is the direction for **shell-wide per-user keyring/Secret Service integration**, not an RFC number and not the StrataAuth authentication authority. Any supported login-time keyring integration is a separate distro PAM/provider decision. No credentials are cached in the compositor, no user secrets service runs in the greeter context, and no second Secret Service provider silently takes over an existing session.

## 4. Modes and seat ownership

**Greeter → Authenticating → Session starting → Desktop → Locking → Locked → Desktop → Session teardown → Greeter.** Sleep/resume is a transition through Locked, not a new login. Security boundaries are enforced independently of any fade or animation.

- **Login:** show trusted pre-login assets. After PAM succeeds, validate account, session/seat identity, user runtime and the safe device path before admitting user applications or presenting Desktop. On cancellation, failure or timeout leave user resources inaccessible and unwind partial session setup.
- **Device continuity is the first technical gate.** A persistent process does not automatically inherit the authenticated session's devices. Prototype a logind-compatible controller and, only if needed, a narrow headless broker for approved descriptors. The design must correctly acquire, pause, acknowledge, resume and release the intended DRM/input capabilities for the active seat and VT. Verify revocation and ownership with real device tests; do not preserve the PID by retaining deprecated/inappropriate device permissions or bypassing policy. If a safe controller cannot be demonstrated, leave this design experimental and report the blocker.
- **Lock:** establish compositor-owned black/input isolation before depending on a StrataAuth client or renderer ornament. Stop normal keyboard/pointer delivery, clipboard/data transfer, screenshots, screencasts, app previews and desktop overlay content. Present only trusted lock surfaces or verified compositor-controlled black on every relevant output. Clear previous generations and stale direct/overlay scanout before unblanking. Hotplugged or re-enabled outputs start protected. Lock-surface loss stays black with bounded retries. A login1 unlock signal, a keyring state or an absorbed UI event does not substitute for the current authenticated unlock transaction.
- **Sleep:** hold and re-arm a logind delay inhibitor for the normal sleep path. For Strata-initiated sleep/hibernate, request it only after secure presentation or proven hardware blanking. A queued GPU frame or locked hint is not proof. External/forced sleep can outlast a delay inhibitor, so prioritize secure blanking and keep resume locked or fail to recovery. Scope VT control to the active seat; never continue using revoked input or output access.
- **Logout:** isolate outputs and revoke app sockets/capabilities first, then stop the session-owned graph and streams. Clear client scenes, GPU imports, clipboard, capture, input/IME, per-user prefs, portal, theme and auth state; release old device authority and return to greeter after cleanup. Do not kill independent TTY/SSH work or other users' sessions. Require a clean second login with a different UID.
- **Crash:** if the lock UI/helper dies, stay locked and start recoverable components with fresh private handles. If the compositor dies, Wayland clients can disconnect; use a bounded safe greeter/recovery DM/TTY path after verified blanking and cleanup. Do not promise transparent compositor restart or expose the old session as fallback.

### Alternate installed sessions

StrataAuth can ultimately select validated distro-installed desktop sessions. Launching another desktop **natively** is an explicit exception to the one-Strata-compositor path: the foreign desktop uses its own compositor/display server and OS session. Relinquish the Strata seat before handoff and reclaim through standard arbitration after safe exit. Do not pretend nesting is the same thing. Hide or disable choices until the native handoff and failure recovery have passed. Same-seat simultaneous desktops, fast user switching and general multi-seat rollout are deferred.

## 5. Implementation order

1. Pin current native and nested baselines. Model mode transitions and failure cases with a fake auth helper in isolated sessions; preserve the current nested test route.
2. In a disposable Fedora VM, prove the same PID across greeter, PAM-established user session and logout with an unprivileged compositor; establish logind/device lifetime and rollback. Keep the feature opt-in.
3. Connect StrataAuth UI, per-session Wayland admission, isolation, and lock/sleep transitions. Reuse current per-output lock epochs and presentation checks rather than adding an alternate authority.
4. Validate native device control, secure sleep/resume and physical output behavior and review the threat model. Only then consider shipping the path or enabling alternate sessions. Keep a known-good recovery DM or TTY available.

## 6. Required acceptance

| Gate | Evidence required |
| --- | --- |
| One native compositor | Same PID and process start identity through greeter, successful login, working desktop, lock, ordinary sleep/resume, unlock, and logout to greeter. One authenticated Strata logind session in the signed-in interval; client connection and session ID survive lock/sleep. |
| Authorization and non-root UI | Distro PAM success/failure, cancel, timeout, disabled account, helper restart and stale response tests. No unauthorized progress, no success inferred from logind hints, and no root compositor or privileged GUI. |
| Session isolation | A-to-B different-UID tests against prior buffers and caches, lock UI sockets, desktop input, clipboard, captures/portals, settings and secrets. Every security boundary advances generation and drops old callbacks; unrelated user/TTY/SSH work survives logout. |
| Device ownership | Native login/logout, VT release/reacquire, hotplug and multi-output testing. No stale DRM/input capability use. A blocked secure seat lifecycle is a stop condition, not a reason to bypass policy. |
| Secure presentation | Capture and frame/flip assertions for lock, output hotplug or re-enable, direct/overlay scanout, scaling/mirroring, suspend/hibernate where supported, resume, crash and timeout. No desktop content/input after lock, no acknowledgment before all outputs are protected, no unlocked frame on resume. |
| Recovery and foreign sessions | Demonstrate safe failure/rollback and no impact on nested host. If a foreign session is offered, verify exclusive native seat handoff, launch failure recovery and fresh greeter after return. |

Record source revision, OS/kernel/systemd/driver, seat and output topology, backend, test type and exact result. Nested and disposable VM/VKMS checks are useful but do not replace a separately authorized real DRM/input/VT and physical suspend/resume pass. Until required gates pass, no default deployment or security claim.

## 7. References

- [Wayland compositor types](https://wayland.freedesktop.org/docs/book/Compositors.html) and [Wayland protocol and model](https://wayland.freedesktop.org/docs/book/Protocol.html).
- [logind D-Bus API](https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html), [pam_systemd](https://www.freedesktop.org/software/systemd/man/latest/pam_systemd.html), [systemd inhibitor locks](https://systemd.io/INHIBITOR_LOCKS/), and [desktop integration](https://systemd.io/DESKTOP_ENVIRONMENTS/).
- [ext-session-lock-v1 protocol](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/blob/main/staging/ext-session-lock/ext-session-lock-v1.xml), [Linux DRM/KMS](https://docs.kernel.org/gpu/drm-kms.html) and [oo7](https://github.com/linux-credentials/oo7).
