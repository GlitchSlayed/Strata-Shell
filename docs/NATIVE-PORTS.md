# Native extension port status

The requested goal is complete native feature parity with both linked upstream projects. This work remains active and incomplete. These are compositor features, not extension-API emulation. Source pins, licenses and translation attribution are recorded in ../THIRD_PARTY.md.

## Blur my Shell — 418a2b157c8f9ed19a894e905268a7b47b20321c

The 12 upstream schemas and all 139 keys are inventoried in upstream/blur-my-shell-settings.json. That inventory is a reference, not a claim that Strata accepts every setting.

| Area | Native status |
| --- | --- |
| Panel background styles | The native panel supports the pinned transparent, light, dark, contrasted and automatic styles. The existing Yaru shell fill remains the default. The appearance-following choice resolves against Strata’s light/dark preference. Turning customization off restores the theme and preserves the saved style, corners and proximity settings. |
| Panel surface transitions | The render thread blends a retained panel strip over the live scene for 500 ms at normal speed, using GNOME St’s quadratic ease-in-out. Reversals resume at the last drawn phase. Fullscreen panel hiding, locking and reduced motion clear the fade. |
| Appearance-based pipelines | Each of the nine native blur surfaces can switch its named pipeline with the shell’s light or dark appearance. The first activation selects the upstream light and dark presets. Manual and style-specific assignments persist independently. |
| Panel gradient | Optional GLES gradient when proximity hides blur. The chosen top or bottom edge fades to transparent across the panel and respects the selected corners. In overview, showing its background behind the panel suppresses the gradient. |
| Window proximity | A mapped application or dialog within five logical pixels of the panel can activate its blur or switch its fill to the theme background. The default is off. Hidden windows, inactive workspaces and DING desktop-icon windows are excluded. |
| Top panel corners | The panel fill, light-theme separator and GLES backdrop support all, top, bottom or no rounded corners. Settings accepts a radius of 0–150 logical pixels, drawn at up to half the panel height. The default is square. |
| Top panel in overview | The panel shows the overview background by default and restores its own pipeline on exit. Independent preferences keep the panel pipeline in overview, force light panel text and icons, or use dark ink in light-style overview. |
| Power Saver | Pauses shell backdrop effects by default when the active system profile is Power Saver. Settings → Effects controls the policy. Leaving Power Saver restores the saved surface choices and pipelines. The shell watches UPower profile changes and service restarts, with periodic refresh as a fallback. |
| Color, luminosity, noise, RGB-to-HSL, HSL-to-RGB | Shader equations translated; typed Rust parameters, ordered GLES passes, premultiplied-alpha processing and configuration validation |
| Color blend modes | All 18 modes from upstream color.glsl are retained; exhaustive pixel comparison pending |
| Pipeline editing | Native ordered stage editor with add, remove, move and parameter controls, shared pipeline and component overrides. Named pipelines have stable IDs shared by their assigned components. The editor supports creating copies, renaming, editing, deleting with confirmation and undo. Components retain their local settings when unlinked. A frosted glass starting preset is available. The preferences library imports named pipelines from upstream version-10 settings files and includes the six pinned factory pipelines. Library export writes a version-10 GVariant key file with Strata method and opacity information for round trips. Whole-settings migration remains pending |
| Blur | Separable Gaussian-style and dual-Kawase kernels. Dual Kawase uses upstream variance-to-level interpolation, weighted downsampling, four-tap intermediate upsampling and a linear final upsample. The ordered Dual Kawase stage blends the source and filtered premultiplied color, darkens it, dithers in component coordinates and optionally masks corners in the final pass. Localized source cropping and fusion with adjacent stages remain pending. |
| Overview workspace corners | Live 0–150 logical-pixel override in Settings, with a switch to follow the typed stylesheet. The wallpaper clip, overlay cutout and animated desktop use the chosen radius at output scale. |
| Rounded blur | Native rounded popover and overview masks, plus an ordered corner stage with separate top/bottom rounding, adjustable radius and straight-edge mode |
| Panel, overview, app folder background, quick settings, calendar, notification banners, window menu, switcher, Run Command | Independent blur method, radius, ordered effects and background opacity for all nine surfaces. Identical visible pipelines reuse a filtered scene texture. |
| Quick Settings and calendar corners | Independent 0–150 logical-pixel overrides apply to each popup’s outline, fill and GLES blur mask. Disabling an override restores the stylesheet radius. |
| Notification banners | The incoming banner has an independent blur switch, ordered pipeline and corner radius. The default radius is 18 logical pixels. Banners and visible popups can use different pipelines simultaneously. When a translucent banner overlaps a popup, its GLES pass samples the composited popup, including its chrome and live switcher previews. |
| Application/window blur and exclusions | Not implemented |
| GNOME wallpaper backgrounds | Default light/dark wallpaper shares the GLES scene and overview blur path. Per-monitor pipeline selection and localized blur damage remain pending. |
| Derivative | GLES one-step, two-step and Laplacian filters with upstream operation and opacity parameters, sampling native texture pixel centers |
| Pixelize, downscale, upscale | Two-pass native pixelization, independently usable stages, box average, triangular and center sampling, partial blocks and per-pass opacity. |
| Refraction / Liquid Glass | Native surface-local GLSL optics, optional dual-Kawase preblur, analytic edge normals, continuous Snell mix, chromatic fringing, Fresnel and specular highlights, edge shadow/glow, tint, zoom, mirror repeat and opacity. The overview backdrop includes the wallpaper, window previews and overview controls. |
| Wave | Surface-local simplex-noise distortion, octave and vapor controls, grain, dispersion, zoom and color adjustment. Visible stages animate at up to 30 ticks per second on a static scene. Reduced motion freezes flow. Resize interpolation follows the configured duration. |
| Image | Native GLES image overlay with 18 blend modes, blend strength and opacity. Tiles at original image dimensions, stretches to the output, or fits to output width. The file chooser accepts installed GdkPixbuf formats. A worker decodes at up to 512 px on the longest edge and the compositor shares the uploaded texture across visible profiles. |
| App folders | The floating folder shows up to three rows and three columns per page. Its GLES background pipeline filters the parent grid icons, labels and wallpaper together. The folder surface and controls remain sharp. Opacity, the surface switch and light/dark assignments are independent of overview. Version-10 files support the upstream appfolder pipeline assignments. The render thread scales and fades the dialog from its parent cell over GNOME’s 200 ms timeline. Reversing direction retains the current size and opacity. Reduced motion skips the transition. The folder filter can cover the whole parent grid or only the rounded dialog. The native style selector includes transparent, light, dark, automatic and the default shell theme. When both areas are blurred, the translucent dialog runs the assigned pipeline again over the filtered parent grid. Its rounded edge confines the second result to the dialog. An opaque dialog skips that pass. |
| Lock screen, screenshots, dock variants | Native targets/integrations not yet implemented |
| Animations, migration, advanced preferences | Not implemented |

Example native pipeline configuration, applied after the current blur pass:

```json
{"effects":[
  {"type":"luminosity","params":{"brightness_multiplicator":0.7,"saturation_multiplicator":1.1}},
  {"type":"color","params":{"color":[0.1,0.2,0.4,0.2],"blend_mode":3}},
  {"type":"noise","params":{"noise":0.04,"lightness":1.0}}
]}
```

Unknown stages are rejected, rather than silently omitted. At most 32 stages are accepted. Shader parameters are clamped to supported upstream ranges.

## Sanket — 416e6c60315a0e018ba905c23504e1cfdbed8ea1

All 24 upstream keys are inventoried in upstream/sanket-settings.json.

| Area | Native behavior |
| --- | --- |
| Notification placement | Upper-right banners, separate or merged Quick Settings notification history. Body text, grouped sources, default and named actions, client replacement and expiry, user dismissal and DND with critical alerts. Transient notifications leave the island when their banner expires and bypass on-disk pin retention. |
| Island controls | Separate island with inset cards, sender and localized GNOME relative timestamps (including Yesterday, weeks, months and years), a More Notifications footer and Clear that preserves pins. Compact newest item or up to two cards in pin order, expandable list and bodies, hover controls, keyboard focus, scrolling, configurable scrollbar, pin priority and optional private on-disk pin retention. |
| Compact toggles | Full-size controls by default. Appearance offers a switch for compact controls and remembers the always, adaptive or on-demand policy. One or two rows, optional volume/brightness, remembered expansion, persistent drag ordering and geometry shared with hit testing. Dragging either half of a split tile reorders it. Hidden devices and compact overflow tiles retain their slots. |
| User avatar | Account image or themed fallback, pill or circle, name source, scale and position. Launch account settings or choose a non-system account from AccountsService. Seat switching uses the display manager. |
| Calendar | Date header, wide/stacked layouts, month navigation, selected-day events from CalendarServer, and timezone-aware analog or compact clocks with pagination. Scrolling over World Clocks changes its page on the dominant axis, with the slide direction mirrored in right-to-left sessions. GNOME Clocks imports use the ClocksIntegration interface, saved GSettings locations and optional libgweather 4. |
| Weather | Native GNOME Weather search-provider client, saved-city filter, localized current conditions, temperature and a location setup link. Seven GLES weather scenes, day/night rendering and a native libadwaita preview gallery. |
| Preferences and motion | Live avatar, island and calendar previews, group reset controls, dedicated Animations panel with live GTK render-node preview, configurable animation speed, reduced-motion handling, cached overlay transitions for calendar, clock and island changes. |

The GNOME Weather search provider supplies the localized city, current conditions and temperature. The optional libgweather 4 path computes today’s high and low from valid hourly measurements for that saved city, using the upstream providers and the user’s temperature unit. For that direct provider access, distributors set `STRATA_WEATHER_CONTACT` to their maintainer contact address or contact-form URL at build time or runtime, as required by libgweather. The base weather card works without it.

The calendar displays six selectable weeks with adjacent-month dates. The shell requests the visible six-week range from CalendarServer and marks occupied dates, including adjacent-month dates. Selecting a day within that grid filters the cached events. The agenda follows CalendarServer’s HasCalendars property and shows “No Events” on empty days. Clicking its header, an entry or the empty state opens the preferred text/calendar application in the Strata session. Evolution uses its calendar desktop action when available. Timed entries show a start and end, instantaneous reminders show one time, and all-day entries have a dedicated label. Multi-day entries display their date range and use the last included date for a midnight end. Arrow keys move by day or week, Page Up and Page Down move by month, and Home selects today. Reopening the menu also selects today. The grid follows the locale’s first weekday and honors the desktop weekday override on systems that expose it. Optional ISO week numbers use each row’s Thursday, including across New Year. Scroll over the grid to change months. A nested two-month navigation check verified requests and rendered events across a year boundary, plus selection of the preceding month's last day with the pointer.

Ctrl-dragging a pinned card onto another sets its position. New pins fill the other slots, and pin retention saves the manual order across sessions. Pinned cards stay in the island when an action runs or the banner is dismissed. Unpin a card to dismiss it from the island. With pin retention enabled, an application closing its notification leaves a local copy without application actions.

Native transitions reuse GLES textures for calendar, clock and island changes. Month rows slide with a stagger, clock pages slide horizontally, dismissed notifications slide and fade, and Quick Settings tiles move and resize over 480 ms between compact and full layouts. Icons shift between centered and leading alignment, labels fade, and controls unique to either layout appear or disappear. Partially clipped layouts use a popover fade. Side-by-side motion and visual comparisons remain open. Display-manager account switching requires a seat exposing the freedesktop DisplayManager interface. Account switching still needs verification on a physical session.

Nested tests exercised notification action delivery, scrolling to the final line of a long message, pin restoration across compositor restarts, drag ordering, month navigation, and live switching between Ubuntu Sans and Adwaita Sans in GTK4. A mock display-manager seat received the selected account from the avatar menu. Agenda and weather tests used private D-Bus fixtures. A clock test imported a real serialized New York station through libgweather. Gallery and scene rendering ran on Mesa software GLES.

## Component blur verification

The nested 1024 × 640 session uses the actual shell controls and native Wayland clients. The panel, overview, Quick Settings, calendar, Run Command, window menu and switcher each receive an independent profile. Captures compare blur off, radii 1 and 24, the two kernels at radius 20, and the component’s processing stages with and without a diagnostic tint. A simultaneous panel/calendar test checks that removing the panel override leaves the calendar unchanged. The GTK editor test adds, adjusts, reorders and removes effects. Surfaceless GLES pixel tests compare the texture scaling shaders with a CPU reference on partial blocks and translucent source pixels.

An odd-sized GLES render compared premultiplied red and alpha with a CPU pyramid for fractional radii. A nested calendar test compared the ordered blur against the base kernel, checked half opacity and independent bottom corners, and reversed the order of blur and an opaque tint.

Fractional-scale tests used a black-to-white wallpaper edge in nested GLES sessions. At 100% and 150%, the 10–90% Gaussian transition measured 27.9 and 41.3 framebuffer pixels. The base Dual Kawase transition measured 19.6 and 29.8 pixels. The ordered Dual Kawase and Liquid Glass preblur stages also scaled with the output. A 20-logical-pixel image tile repeated every 20 and 30 physical pixels respectively. Separate captures checked the rounded boundary of the corner, Dual Kawase and Liquid Glass stages. The ordered blur regression checks translucent bands against CPU pixels at 75%, 100%, 125% and 200%, including the final upsample at the framebuffer edges.

A nested shared-pipeline test linked the panel and calendar, changed a diagnostic tint once, and checked both surfaces in the captured frame. Unlinking restored the calendar’s local tint while the panel kept the shared tint. The display-backed GTK test covered copy, rename, assigning a second component, editing through it, delete cancellation and undo. Persistence tests covered overlapping edits from two settings windows.

The image-overlay check used a transparent, non-power-of-two tile behind the calendar. Nested captures verified tile, stretch and fit-to-width placement, transparent pixels, a missing file and zero blend. Across 1,218 sampled backdrop pixels per mode, the 97th-percentile maximum RGB channel error against a CPU calculation stayed below three 8-bit levels for all 18 modes.

## Verification limitations

Software-EGL nested tests verify rendering paths only. This environment lacks physical GPU devices, PipeWire/WirePlumber and NetworkManager service coverage; hardware acceleration performance and real audio/network actions still require a desktop integration test. Missing services disable their controls. External CLI probes run on a worker thread with timeouts; they are not D-Bus service integrations yet.
