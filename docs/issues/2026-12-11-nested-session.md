# Nested-session findings — 2026-12-11

Issues observed while running Strata Shell in a nested Wayland session on real hardware.

## Environment

| Item | Value |
| --- | --- |
| Strata Shell commit | `8cf5780` (`main`) |
| Build | `cargo build --locked --release --features settings-app --bins` |
| Session | Nested Wayland session (`winit` backend) |
| Launch command | `./target/release/strata-shell --command "$PWD/target/release/strata-settings"` |
| GPU / renderer | AMD Radeon RX 5700 XT, hardware GLES (`/dev/dri/renderD128`) |
| Wayland socket | `wayland-1` |
| Session outcome | Ran ~12 minutes, exited cleanly when the host window closed (not a compositor crash) |

The nested session log also contains environment warnings that are recorded here so they are not confused with the findings below:

- `resvg::image: Images decoding was disabled by a build feature`
- `Cannot launch kgx` (optional application not installed) and `Cannot start swaylock` (external locker dependency; see finding 12)
- Eyropper and Calendar keyring errors are host-environment noise

## Findings

| # | Finding | Type |
| --- | --- | --- |
| 1 | Tiling snap / top popup is broken and inaccurate | bug |
| 2 | All windows cannot be clicked; dragging anywhere moves the window | bug |
| 3 | Windows cannot be resized from their borders | bug |
| 4 | Overview → app-grid animation and other shell animations are not smooth | bug |
| 5 | First overview dock entry is blacked out | bug |
| 6 | Overview dock icons are blurry while app-grid icons are crisp | bug |
| 7 | Overview search cannot type certain letters | bug |
| 8 | Drag-to-reorder is missing in the app grid and dock | enhancement |
| 9 | Icon rendering is unclear and not crisp in general | bug |
| 10 | Next overview open returns to the app grid instead of the overview | bug |
| 11 | Search needs substantial work; add an optional Raycast-style runner | enhancement |
| 12 | Session lock depends on swaylock instead of a built-in locker | bug |

### Tracking issues

- #1 Tiling snap popup is broken and inaccurate — https://github.com/GlitchSlayed/Strata-Shell/issues/1
- #2 All windows cannot be clicked; dragging anywhere moves the window — https://github.com/GlitchSlayed/Strata-Shell/issues/2
- #3 Windows cannot be resized from their borders — https://github.com/GlitchSlayed/Strata-Shell/issues/3
- #4 Overview → app grid and other shell animations are not smooth — https://github.com/GlitchSlayed/Strata-Shell/issues/4
- #5 First overview dock entry is blacked out — https://github.com/GlitchSlayed/Strata-Shell/issues/5
- #6 Overview dock icons are blurry while app-grid icons are crisp — https://github.com/GlitchSlayed/Strata-Shell/issues/6
- #7 Overview search cannot type certain letters — https://github.com/GlitchSlayed/Strata-Shell/issues/7
- #8 Add drag-to-reorder for the app grid and dock — https://github.com/GlitchSlayed/Strata-Shell/issues/8
- #9 Icon rendering is unclear and not crisp — https://github.com/GlitchSlayed/Strata-Shell/issues/9
- #10 Opening the overview after leaving the app grid returns to the app grid — https://github.com/GlitchSlayed/Strata-Shell/issues/10
- #11 Improve search and add an optional Raycast-style runner — https://github.com/GlitchSlayed/Strata-Shell/issues/11
- #12 Session lock depends on swaylock instead of a built-in locker — https://github.com/GlitchSlayed/Strata-Shell/issues/12

### Design work

These findings share structural causes — geometry derived three times, no reusable motion primitives, and a single combined shell raster — so they are tracked separately as design work rather than fixed finding by finding.

| # | Scope | Findings |
| --- | --- | --- |
| [#13](https://github.com/GlitchSlayed/Strata-Shell/issues/13) | Lightweight retained presentation tree for animated shell subtrees (dock, app grid, workspace thumbnails, popups), emitting `transitions::Layer`s | 4, 5, 6, 9 |
| [#14](https://github.com/GlitchSlayed/Strata-Shell/issues/14) | Shared animation primitives: tween type, GNOME easing modes, duration table, sibling delay | 4 |
| [#15](https://github.com/GlitchSlayed/Strata-Shell/issues/15) | Layout as a shared contract: one trait, one retained instance for overview/dash, bounds and hit-region invariants | 5, 6 |
| [#16](https://github.com/GlitchSlayed/Strata-Shell/issues/16) | One bounds tree for paint, input hit-testing and accessibility (`Shell::control_at` over `semantic_surfaces`) | 2, 3, 7, 10 |
| [#17](https://github.com/GlitchSlayed/Strata-Shell/issues/17) | Formal window presentation identity across capture, import, previews, damage and frame callbacks | 4, 6 |
| [#18](https://github.com/GlitchSlayed/Strata-Shell/issues/18) | Icon resolution policy: Yaru → Adwaita → per-context default, one infallible resolver | 5, 6, 9 |
| [#19](https://github.com/GlitchSlayed/Strata-Shell/issues/19) | Pinned upstream sync for bundled Yaru icons and the native OLED stylesheet | 5, 6, 9 |

---

### 1. Tiling snap / top popup is broken and inaccurate

**Reproduction**

1. Enable tiling.
2. Drag a window toward the top edge of the screen so the snap-assistant layout previews appear.
3. Move the pointer across the previews.

**Expected**

The top preview popup renders correctly and accurately represents the tile that will be chosen. Preview geometry, highlight, and the final window placement agree, matching the rest of the shell and the Tiling Shell reference extension.

**Actual**

The top popup is visually broken and the highlighted preview is very inaccurate: the preview does not reliably correspond to the resulting tile. The interaction feels inconsistent with the rest of the shell.

**Code pointers**

- `src/tiling.rs` — `drag_tiling` builds the mini preview geometry and snap selection. `width` is clamped to 96 px per layout and the hit test uses `tile.area(mini, 0, 0)` while rendering uses `tile.area(mini, 3, 3)`.
- `src/tile_preview.rs` — snap-assistant mini previews are drawn here, with a 14 px slide-in and `snap_time` animation.
- `src/shell.rs` — `layout_cards` and the panel layout chooser popup.

**Notes**

The report covers both the drag-to-top snap assistant and the panel tiling-layout chooser. If the reported "top popup" refers specifically to one of these, this section should be split when the issue is fixed.

---

### 2. All windows cannot be clicked; dragging anywhere moves the window

**Reproduction**

1. Open any application window (first noticed with Strata Settings).
2. Click any control or content in the window.
3. Press and drag anywhere inside the window body.

**Expected**

Clicks reach the focused application and activate the control under the pointer. Only a titlebar/decoration drag moves the window.

**Actual**

No window receives clicks, and dragging anywhere in a window moves the whole window instead of interacting with the app. This is not specific to Settings: it affects all client windows.

**Code pointers**

- `src/input.rs` — `pointer_button` decides between shell UI, focus/modal handling, `wm_pointer_action`, and forwarding the button event to the client.
- `src/mouse_bindings.rs` — `wm_pointer_action` starts a `MoveSurfaceGrab` for pointer button `0x110` when `pointer_preferences.modified(mods)` is true. `modified` derives its mask from `org.gnome.desktop.wm.preferences mouse-button-modifier`, which defaults to `<Super>`.
- `src/grabs/move_grab.rs` — the move grab relocates the window on any pointer motion.

**Notes**

This looks like a modifier-state problem rather than an application-specific problem: if the shell believes `<Super>` is still held (for example because the nested session opened the overview with Super and never saw the release), every plain left press is treated as a modified window move and is swallowed before it reaches the client. Capturing `modifiers_state()` and `intercepted_keys` at the time of the click would confirm it.

**Related design work**

- #16 — unify paint, input and accessibility bounds so the shell/client boundary is one hit test rather than a modifier shortcut.

---

### 3. Windows cannot be resized from their borders

**Reproduction**

1. Open any resizable window.
2. Hover the left, right, top, or bottom edge or a corner.
3. Drag without holding a modifier.
4. Compare with the window context menu → **Resize**.

**Expected**

Dragging a window border or corner resizes the window. Client-side resize handles provided by the app also work. This is the standard GNOME behaviour and what apps expect from an xdg-shell compositor.

**Actual**

Border drags do nothing. Resizing only works through the shell window menu (**Resize**) or through modified pointer chords. There is no unmodified edge hit-test in the pointer path.

**Code pointers**

- `src/mouse_bindings.rs` — `edges()` is used only by `wm_pointer_action`, which is gated on `pointer_preferences.modified(mods)` and pointer buttons `0x110..=0x112`. A plain left press never reaches `ResizeSurfaceGrab`.
- `src/grabs/resize_grab.rs` — actual resize grab implementation.
- `src/handlers/xdg_shell.rs` — `resize_request` handles client-requested resizes; this path is separate from compositor-side border resizing.

**Related design work**

- #16 — one bounds tree for paint, pick and accessibility; edge hit-testing should agree with what is painted and what a11y reports.

---

### 4. Overview → app-grid animation and other shell animations are not smooth

**Reproduction**

1. Open the overview.
2. Click **Show Apps** (or press the app-grid shortcut).
3. Watch the transition, then repeat with the overview open/close and workspace transitions.

**Expected**

A smooth, GNOME-like slide/fade with even frame pacing. The animation should feel native and match the quality of the rest of the shell.

**Actual**

The overview → app-grid transition is visibly janky. The whole grid layer slides down while cross-fading, and other shell animations also feel uneven. It reads as a full-screen texture move rather than an animated layout transition.

**Code pointers**

- `src/scene_motion.rs` — `Motion::Grid` shifts the captured grid texture by 8% of the output height and cross-fades it with the overview texture; the generic transition is 250 ms with a cubic ease-out. The retained full-screen textures are sampled every frame.
- `src/scene_motion.rs` — `Motion::Overview` / `Motion::Workspace` use the same retained-texture approach.
- `src/shell.rs` — `invalidate_overlay`, cached raster publication, and `can_reuse_scene_snapshot` govern how often the shell layer is repainted.

**Notes**

This is a visual observation; it should be paired with frame-timing data (render thread trace or compositor frame timestamps) when the issue is picked up. The full-screen cross-fade design is likely the main reason it feels less smooth than GNOME.

**Related design work**

- #14 — shared tween type, named easing modes, one duration table and sibling delay. This is the prerequisite for matching GNOME's transitions.
- #13 — retained presentation node so the app grid animates as a moving page instead of two full-screen texture blends.
- #17 — window presentation identity; workspace motion and previews currently re-key windows at every stage.

---

### 5. First overview dock entry is blacked out

**Reproduction**

1. Open the overview.
2. Look at the left-most icon in the dock.

**Expected**

The first pinned application renders its icon like every other dock entry.

**Actual**

The first dock slot is black/empty. It is not clear which application it is supposed to be.

**Code pointers**

- `src/dash.rs` — `favorites()` returns `org.gnome.Console` first with `icon: "org.gnome.Console"`. The desktop ID is used directly as the icon name.
- `src/shell.rs` — the overview dock loop draws `item.map_or("view-app-grid-symbolic", |app| app.icon.as_str())` with no fallback. If the icon theme has no matching entry, the slot paints nothing (black).
- `src/shell.rs` — the app-grid path, by contrast, falls back to `application-x-executable` when an app icon cannot be resolved.

**Notes**

The black slot is consistent with a failed icon lookup for the Console entry. Other default dock entries (`org.gnome.Nautilus`, `org.gnome.Calendar`) use the same ID-as-icon-name pattern and may be affected on themes that do not ship those icons.

**Related design work**

- #13 — paint the dock from resolved paint nodes with a fallback instead of a name lookup.
- #15 — dash geometry and overview layout become one retained instance instead of being recomputed per caller.
- #18 — icon resolution policy: Yaru → Adwaita → context default, so a missing icon can never paint an empty slot.
- #19 — pinned upstream Yaru sync, so the bundled tree and native stylesheet are traceable to a known revision.

---

### 6. Overview dock icons are blurry while app-grid icons are crisp

**Reproduction**

1. Open the overview and look at the dock icons.
2. Open the app grid and compare the same applications' icons.

**Expected**

The same application icon has the same sharpness at the same effective size in both places.

**Actual**

Dock icons look blurry/soft, while the same icons in the app grid are clear.

**Code pointers**

- `src/shell.rs` — the dock computes `icon_size = slot.min(40).min(...)` and paints through `Shell::icon`, i.e. `icons.draw(...)` with a 40 px logical extent.
- `src/app_grid.rs` — the grid uses `icon_size: 48` by default.
- `src/icons.rs` — `Icons::image` computes `extent = px(logical_extent, scale)` and `asset_scale = ceil(scale)`, then asks the theme resolver for an asset. PNG assets are resized with `Lanczos3`; SVG assets are rasterized with resvg.
- `src/icon_theme.rs` — `Resolver::lookup` ranks theme directories by nominal size and scale.

**Notes**

Both paths share the same rasterizer, so the difference is likely in the selected source size / effective extent or in the overlay layer the dock is painted into (the dock is part of the overview chrome, which is also used as a blur source). It needs a side-by-side pixel comparison at 1x, 1.5x, and 2x output scales.

**Related design work**

- #13 — rasterize each dock icon once at physical scale into the existing sprite atlas and draw it as a quad, so dock and grid cannot sample differently.
- #15 — a single retained dash layout shared by paint, input and semantics.
- #17 — per-window/preview element identity, so the icon path used for a preview is the one that gets composed.
- #18 — Yaru → Adwaita → default resolution, so both surfaces select the same themed asset.
- #19 — pinned Yaru icon tree, so dock and grid sample the same known artwork.

---

### 7. Overview search cannot type certain letters

**Reproduction**

1. Open the overview so the search entry is focused.
2. Type words containing letters used by shell shortcuts, for example `a`, `v`, `m`, `s`, `q`, `n`, `l`, `o`, `h`.
3. Repeat immediately after opening the overview with the Super key.

**Expected**

Every printable character is inserted into the search field. Shell shortcuts that require `<Super>` must not fire on plain letters.

**Actual**

Some letters are swallowed or trigger shell actions, so the query cannot be typed normally.

**Code pointers**

- `src/input.rs` — the keyboard filter runs shortcut lookup before the overview query handling. `super_key` intercepts every key while the overlay key is considered held, and the overview branch only appends `keys.modified_sym().key_char()` after many earlier intercepts.
- `assets/shortcuts.json` — shortcuts bound to letters include `<Super>a` (Show applications), `<Super>v` / `<Super>m` (calendar), `<Super>s` (quick settings), `<Super>q` (quit), `<Super>n`, `<Super>l`, `<Super>o`, `<Super>h`.
- `src/mouse_bindings.rs` — `overlay_key` reads `org.gnome.mutter overlay-key`, so the "Super" state used by the keyboard filter follows the host setting.

**Notes**

The most likely trigger is a latched modifier in the nested session: the shell sees `<Super>` as held after the overview was opened, so plain letters are treated as `<Super>` chords. This is also the most likely cause of finding 2.

**Related design work**

- #16 — the search entry, result rows and every other control resolve input through one semantic bounds tree, so focus and hit-testing cannot disagree with what is painted.

---

### 8. Drag-to-reorder is missing in the app grid and dock

**Reproduction**

1. Open the app grid and drag an app icon to another grid position.
2. Drag an app icon from the grid onto the dock.
3. Drag a dock icon to another dock position.

**Expected**

Icons can be reordered by dragging, matching GNOME's app grid and dash. Dragging onto a folder merges it, and dragging onto the dock pins it.

**Actual**

There is no pointer drag-to-reorder for grid positions or dock order. The grid press path supports drag-to-dock and folder merging, and the keyboard can move a grid app with Ctrl+Arrow, but pointer reordering is not implemented. The dock has no pointer drag path at all.

**Code pointers**

- `src/app_grid.rs` — `Press`, `order`, and tab/hit-test state; `move_grid_app` exists for keyboard reordering.
- `src/input.rs` — `grid_press` handling on release: `drop_grid_favorite`, merge-target selection, and page indicators.
- `src/dash.rs` — `pinned_ids`, `save_pinned_ids`, and `drop_grid_favorite` provide the persistence primitives, but there is no dash drag source.
- `src/shell.rs` — `move_grid_app` keyboard path.

**Notes**

The persistence layer is already present (`dash_favorites`), so this is mostly an interaction/design gap.

---

### 9. Icon rendering is unclear and not crisp in general

**Reproduction**

1. Inspect panel icons, dock icons, and app-grid icons on a fractional-scale output.
2. Compare symbolic and full-color application icons with their theme files.

**Expected**

Icons are anti-aliased, rendered at the correct physical size, and use a source asset that matches the output scale. Missing icons fall back to a visible placeholder.

**Actual**

Icon rendering is generally soft/uneven, especially for application icons, and some icons appear incomplete or missing.

**Code pointers**

- `src/icons.rs` — `extent = px(logical_extent, scale)`; `asset_scale = ceil(scale)`; SVGs are rasterized with resvg at the requested extent; PNG/XPM assets are resized with Lanczos3.
- `src/icon_theme.rs` — directory ranking by nominal size and scale.
- `src/shell_ui/icon.rs` — `IconSlot` extent/origin rounding and `fits` logic.
- `src/output_scale.rs` — `px`/`rect` rounding used by every icon placement.

**Notes**

The session log repeats `resvg::image: Images decoding was disabled by a build feature`. Any SVG icon that embeds a raster image will therefore lose that image, which can produce incomplete or blank icons. The `resvg` feature set used by the build should be checked. The `asset_scale = ceil(scale)` choice also means a 1.25x output requests 2x assets while painting at 1.25x, which can look soft if the resolver picks a nominal size that is too small.

**Related design work**

- #13 — rasterize icons once at physical scale into the existing sprite atlas and draw them as quads, removing resampling of a logical-size raster.
- #15 — shared icon metrics in the layout contract, so dock and grid agree on effective size.
- #16 — icon bounds become semantic bounds, so paint and accessibility cannot diverge.
- #18 — an infallible resolver with Adwaita and context-default stages, so incomplete SVGs or missing names fall back instead of rendering blank.
- #19 — pinned Yaru assets and native stylesheet values, so rendering differences are reproducible against a known upstream revision.

---

### 10. Next overview open returns to the app grid instead of the overview

**Reproduction**

1. Open the app grid.
2. Launch an application (or press Escape until the desktop is visible).
3. Invoke the overview again with the overview key or a Super tap.

**Expected**

The next invocation opens the overview, the same way GNOME does, regardless of which shell page was used previously.

**Actual**

The app grid can reappear directly. The shell appears to retain the previous grid page instead of resetting to the overview.

**Code pointers**

- `src/input.rs` — Super tap release handler: `let double = last_super_tap...; state.shell.grid_open = double; state.shell.overview = double || !state.shell.overview;`. A quick second Super tap opens the grid.
- `src/input.rs` — `shortcut_action("overview")` explicitly clears `grid_open`, but other paths do not.
- `src/shell.rs` — `launch_application` sets `overview = false` but leaves `grid_open` untouched; `launch_app_default` / `activate_app_item` are inconsistent about clearing it.
- `src/shell.rs` — `overview_escape` walks back search → folder → grid → overview, so Escape from the grid leaves `overview = true, grid_open = false`.

**Notes**

The stale `grid_open` flag is the likely mechanism. Double-Super opening the app grid is also a GNOME divergence: in GNOME, the app grid is opened with Super+A, not by double-tapping Super.

**Related design work**

- #16 — one bounds tree drives paint, pick and accessibility; the page state that decides what is visible and what is clickable should be resolved once.

---

### 11. Search needs substantial work; add an optional Raycast-style runner

**Reproduction**

1. Open the overview and type an application name.
2. Try partial words, acronyms, file names, settings, calculations, and actions.

**Expected**

Search is fast, fuzzy, keyboard-first, and covers applications plus useful actions/results. An optional Raycast-style runner mode provides commands, calculations, file search, and quick actions without leaving the keyboard.

**Actual**

Search is a basic application-name fuzzy index. It does not cover files, settings panes, actions, or calculations, and the typing problems in finding 7 make it unreliable in practice. There is no runner mode.

**Code pointers**

- `src/search_index.rs` — background desktop-entry index using `SkimMatcherV2`; only applications are indexed.
- `src/search_text.rs` — entry and result-row layout.
- `src/input.rs` — overview query handling, Tab traversal, and activation.
- `src/run_dialog.rs` — a separate run-command dialog already exists and may be a useful base for a runner.

**Notes**

This is a feature request, not a regression. The existing run dialog and application index are reasonable building blocks for an optional runner mode.

---

### 12. Session lock depends on swaylock instead of a built-in locker

**Reproduction**

1. Lock the session (screensaver shortcut or session-lock path).
2. Try it on a system where `swaylock` is not installed.

**Expected**

Strata Shell provides its own locker. GNOME-native applications such as Nautilus, GNOME Console (`kgx`), and GNOME Calendar are acceptable default apps; the shell should not depend on non-GNOME desktop utilities.

**Actual**

`start_locker` execs `swaylock`. Without it, locking fails and the log reports `Cannot start swaylock`. The shell is therefore dependent on an external Sway/Wayland utility instead of owning the lock experience.

**Code pointers**

- `src/session_lock.rs` — `start_locker` builds `Command::new("swaylock")` and reports `Cannot start swaylock`.
- `src/session_lock.rs` — the compositor already implements the `ext-session-lock` server side (`SessionLocker`, `LockedOutput`); the missing piece is a Strata-owned locker client.

**Notes**

Direction: keep GNOME-native default applications, but replace the external `swaylock` process with a built-in Strata locker. `docs/DESKTOP-GUIDE.md` still mentions `weston-terminal`; align that documentation with the GNOME-native policy separately.

---

## Follow-up

Each finding above is tracked as a separate GitHub issue on `GlitchSlayed/Strata-Shell` (#1–#12, listed under **Tracking issues**). Several findings share structural causes, so the enabling work is tracked separately under **Design work** (#13–#19). When a finding or design issue is fixed, link the fix back to this report and update the tables.
