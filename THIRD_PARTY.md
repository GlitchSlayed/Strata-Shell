# Source attribution and licenses

Strata Shell is now distributed under GPL-3.0-only because it includes native translations of Blur my Shell shaders. See LICENSE. Existing Smithay-derived code retains its MIT notices in licenses/SMITHAY-MIT.txt and vendor/smithay/LICENSE.txt. Rust dependencies retain their own licenses.

## Blur my Shell

Source: https://github.com/aunetx/blur-my-shell
Pinned revision: 418a2b157c8f9ed19a894e905268a7b47b20321c
Copyright: aunetx and Blur my Shell contributors. License: GPL v3.

Translated sources: src/effects/color/{color,luminosity,rgb_to_hsl,hsl_to_rgb}.glsl and src/effects/texture/{noise,derivative,downscale,upscale,image}.glsl. Native adaptations are in assets/shaders/bms/ and src/pipeline*.rs. Cogl interfaces were replaced with Smithay GLES interfaces; original shader equations and blend-mode behavior are retained. Parameter representations and uniform bindings are implemented in Rust. The native dual-Kawase pyramid in src/kawase.rs and assets/shaders/bms/kawase.frag adapts the sampling rules from src/effects/blur/kawase_sampling.js and kawase_passes.js. The schema inventory in docs/upstream/blur-my-shell-settings.json and the six factory preset definitions in data/bms-pipelines.gv are derived from the upstream schema. The ordered blur output adapts the brightness, opacity, and dither equations in kawase_passes.js.

This is an incomplete native port. It does not load GJS, Clutter, Cogl, or GNOME extensions.

The native refraction, wave and corner shaders adapt the pinned Blur my Shell files in `src/effects/refraction`, `src/effects/wave` and `src/effects/corner`. The refraction shader retains the upstream notice recording permission from winaviation to redistribute that port of Liquid (Gl)ass under GPL v3. The wave shader retains the Ashima Arts and Stefan Gustavson MIT notice for simplex noise.

## Sanket

Source: https://github.com/NarkAgni/sanket
Pinned revision: 416e6c60315a0e018ba905c23504e1cfdbed8ea1
Copyright: NarkAgni and Sanket contributors. License: GPL v3.

The native clock faces and GLES weather artwork adapt Sanket’s `src/ui/AnalogClock.js` and `src/lib/WeatherArt.js`. The notification island, compact controls, avatar, calendar layout, transitions and settings use the pinned source as a behavioral reference. Native code lives in `src/` and `assets/shaders/weather.frag`. The upstream extension is licensed under GPL v3. The schema inventory is recorded in `docs/upstream/sanket-settings.json`.

## Fonts

The bundled Ubuntu Sans and Ubuntu Sans Mono faces are static TTFs from Canonical’s Ubuntu Sans fonts revision `9554af00fb9d438a12c916df8451c10dcedc9b7e`. They retain the Ubuntu Font Licence 1.0 in `assets/UBUNTU-FONT-LICENCE`. [Canonical Ubuntu Sans sources](https://github.com/canonical/Ubuntu-Sans-fonts/tree/9554af00fb9d438a12c916df8451c10dcedc9b7e/fonts/ttf)

GNOME Adwaita Sans and Adwaita Mono, revision 301f8351840087c0bcd5f3f97aae37b3734b8648; SIL Open Font License. See assets/ADWAITA-FONTS-LICENSE. Strata ships the default Yaru icon and cursor theme from Canonical’s Yaru revision `6c447c74e711cc23f6068df765135c2813b82ca6`. The upstream assets and links are in `data/share/icons/Yaru`, with the installed index generated from Yaru’s theme metadata. Copyright, attribution and license notices are in `licenses/yaru`. The Dark Style glyph comes from the same revision’s GNOME Shell icon set. Installed themes take precedence.

## GNOME Shell UI reference and wallpaper

The panel, overview, Quick Settings and Run Command UI use GNOME Shell 51.1 as their visual and behavioral reference. The native implementation and comparison notes are described in [GNOME-51.md](docs/GNOME-51.md).

The default app-folder identifiers and membership lists follow GNOME Shell 51.1. The bundled System and Utilities directory labels use its translations. Regenerate them with `tools/import-folder-translations.py` and Python polib.

The notification age catalogs in `data/share/locale` use GNOME Shell 51.1 translations and their original gettext plural rules. Regenerate them with `tools/import-notification-translations.py` and Python polib. The calendar and agenda translations in `data/calendar.tsv`, `data/calendar-cards.tsv` and `data/agenda.tsv` and overview search translations in `data/overview-search.tsv` come from the GNOME Shell 51.1 language teams and their gettext catalogs. The overview search importer accepts older punctuation variants. The agenda importer uses earlier standalone translations of Today, Yesterday and Tomorrow when a locale lacks a current entry. [GNOME Shell translation sources and contributor credits](https://gitlab.gnome.org/GNOME/gnome-shell/-/tree/51.1/po)

The two PNG files in `assets/backgrounds` derive from the default Adwaita light and dark wallpapers by Jakub Steiner, © 2026, licensed under Creative Commons Attribution-ShareAlike 3.0. Strata resized the originals to 1536 × 1536 and converted them from JPEG XL to sRGB PNG. The bundled PNGs use an opaque alpha channel and lossless Sub filtering for direct RGBA decoding. These derivatives retain the same license. [Original artwork, GNOME Backgrounds 51.0.1](https://github.com/GNOME/gnome-backgrounds/tree/e2e7f0553df48c9c81e02eebaee4b9450952a31f/backgrounds) · [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/)

The shell stylesheet uses selected colors and corner radii from Ubuntu Yaru, revision `6c447c74e711cc23f6068df765135c2813b82ca6`. The preset RGB values follow Yaru's accent palette. Strata renders the stylesheet with its native shell renderer and resolves symbolic glyphs through the configured freedesktop icon theme. [Yaru shell styles](https://github.com/ubuntu/yaru/tree/6c447c74e711cc23f6068df765135c2813b82ca6/gnome-shell/src/gnome-shell-sass) · [Yaru accent colors](https://github.com/ubuntu/yaru/blob/6c447c74e711cc23f6068df765135c2813b82ca6/common/accent-colors.scss.in)

## Tiling Shell

The bundled four default tile layouts come from Tiling Shell revision `5c3c052cf095d10ad3a468205c6b647d05bacba7`, licensed under GPL v3. The normalized tile coordinates, groups, activation modifiers, gap defaults and edge modes follow that revision. The compositor integration and libadwaita editor are implemented in Rust. [Upstream source and license](https://github.com/domferr/tilingshell/tree/5c3c052cf095d10ad3a468205c6b647d05bacba7)

Panel clock format translations in `data/wall-clock.tsv` come from the GNOME Desktop language teams. [GNOME Desktop translation sources](https://github.com/GNOME/gnome-desktop/tree/608f2ace84c2668b174d9993d370959fa0a1ab21/po)

## AT-SPI

The D-Bus interface declarations in `src/shell_accessibility` follow GNOME’s at-spi2-core protocol. The upstream license is included in `licenses/AT-SPI-LGPL-2.1.txt`. [AT-SPI protocol definitions](https://gitlab.gnome.org/GNOME/at-spi2-core/-/tree/main/xml)

## Native display scaling

The Rust monitor-density policy follows Mutter 51.1’s fractional scale selection and physical-size exclusions. The upstream monitor implementation is © Red Hat and contributors, licensed under GPL-2.0-or-later. [Monitor scale selection](https://github.com/GNOME/mutter/blob/51.1/src/backends/meta-monitor.c) · [Physical-size exclusions](https://github.com/GNOME/mutter/blob/51.1/src/backends/meta-monitor-manager.c)
