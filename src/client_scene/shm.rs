//! Eligibility, damage and upload lifetime for a captured fullscreen tree.
//! Only metadata from successful presentations survives on the output worker.
use super::{ClientScene, Coverage, SurfaceTreeSnapshot, Window, physical_bounds};
use smithay::backend::allocator::{
    Buffer as _, Fourcc, Modifier, dmabuf::Dmabuf, format::has_alpha,
};
use smithay::{
    backend::renderer::{
        element::Id,
        utils::{Buffer, CommitCounter, DamageSnapshot},
    },
    reexports::wayland_server::protocol::{wl_shm::Format, wl_surface::WlSurface},
    utils::{Buffer as BufferCoords, Logical, Physical, Point, Rectangle, Size, Transform},
    wayland::shm::with_buffer_contents,
};

pub(crate) enum LayerStorage {
    Shm,
    Prime(Dmabuf),
    Solid([f32; 4]),
}

pub(crate) struct SampledLayer {
    pub buffer: Buffer,
    pub storage: LayerStorage,
    pub surface: Id,
    pub damage: DamageSnapshot<i32, BufferCoords>,
    pub opaque: bool,
    pub raster: Size<i32, BufferCoords>,
    pub source: Rectangle<f64, BufferCoords>,
    pub transform: Transform,
    pub opacity: f32,
    pub bounds: Rectangle<i32, Physical>,
}

fn aligned_source(
    source: Rectangle<f64, BufferCoords>,
    transform: Transform,
    bounds: Rectangle<i32, Physical>,
) -> Option<Rectangle<i32, BufferCoords>> {
    let rounded = source.to_i32_round::<i32>();
    let oriented = transform.transform_size(rounded.size);
    (rounded.to_f64() == source && (oriented.w, oriented.h) == (bounds.size.w, bounds.size.h))
        .then_some(rounded)
}

impl SampledLayer {
    pub(crate) fn is_solid(&self) -> bool {
        matches!(self.storage, LayerStorage::Solid(_))
    }
    pub(crate) fn staged(&self) -> bool {
        matches!(self.storage, LayerStorage::Shm)
    }
    pub(crate) fn filtered(&self) -> bool {
        aligned_source(self.source, self.transform, self.bounds).is_none()
    }
}

/// A presented layer's footprint and timeline, without an attachment or SHM
/// pointer. Holding this across frames must not postpone wl_buffer.release.
#[derive(Clone, PartialEq)]
pub(crate) struct LayerStamp {
    surface: Id,
    attachment: Id,
    commit: CommitCounter,
    raster: Size<i32, BufferCoords>,
    source: Rectangle<f64, BufferCoords>,
    transform: Transform,
    opacity: f32,
    opaque: bool,
    bounds: Rectangle<i32, Physical>,
}

impl LayerStamp {
    /// Changing only the destination, viewport, orientation or opacity does
    /// not alter texels. An attachment identity alone is insufficient because
    /// a client may damage and recommit the same SHM buffer.
    pub(crate) fn same_pixels(&self, layer: &SampledLayer) -> bool {
        self.surface == layer.surface
            && self.attachment == Id::from_wayland_resource(&*layer.buffer)
            && self.commit == layer.damage.current_commit()
            && self.raster == layer.raster
            && self.opaque == layer.opaque
    }

    /// Preserve unchanged raster texels, including areas not currently
    /// selected by the viewport. Destination damage and raw image damage
    /// occupy different coordinate spaces and must not be interchanged.
    pub(crate) fn upload_region(
        &self,
        layer: &SampledLayer,
    ) -> Option<Rectangle<i32, BufferCoords>> {
        if self.same_pixels(layer) {
            return None;
        }
        let full = Rectangle::from_size(layer.raster);
        if self.surface == layer.surface
            && self.raster == layer.raster
            && self.opaque == layer.opaque
            && let Some(damage) = layer.damage.damage_since(Some(self.commit))
            && let Some(bounds) = damage.iter().copied().reduce(Rectangle::merge)
            && let Some(clipped) = full.intersection(bounds)
        {
            return Some(clipped);
        }
        Some(full)
    }

    fn same_mapping(&self, old: &Self) -> bool {
        self.surface == old.surface
            && self.raster == old.raster
            && self.source == old.source
            && self.transform == old.transform
            && self.opacity == old.opacity
            && self.opaque == old.opaque
            && self.bounds == old.bounds
    }
}

mod damage;

/// Only the fullscreen desktop that normally clears to black can supply
/// letterbox bars or show a translucent root without a wallpaper texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SampledBackdrop {
    Replaced,
    Blended,
    Letterboxed,
    Wallpaper,
}

impl SampledBackdrop {
    fn classify(
        bounds: Rectangle<i32, Physical>,
        output: Rectangle<i32, Physical>,
        opaque: bool,
        allow_black: bool,
    ) -> Option<Self> {
        if bounds.is_empty() || !bounds.overlaps(output) {
            return None;
        }
        if !bounds.contains_rect(output) {
            return allow_black.then_some(Self::Letterboxed);
        }
        if opaque {
            Some(Self::Replaced)
        } else {
            allow_black.then_some(Self::Blended)
        }
    }
}

#[test]
fn partial_coverage_requires_an_explicit_fullscreen_clear() {
    use SampledBackdrop::*;
    let output = Rectangle::from_size((1280, 800).into());
    let classify = |x, y, w, h, opaque, black| {
        SampledBackdrop::classify(
            Rectangle::new((x, y).into(), (w, h).into()),
            output,
            opaque,
            black,
        )
    };
    assert_eq!(classify(67, 45, 1146, 710, true, true), Some(Letterboxed));
    assert_eq!(classify(-11, -7, 1302, 814, true, true), Some(Replaced));
    assert_eq!(classify(-11, -7, 1302, 814, false, true), Some(Blended));
    for opaque in [true, false] {
        assert_eq!(classify(0, 0, 1279, 800, opaque, false), None);
        assert_eq!(classify(1, 0, 1280, 800, opaque, false), None);
        assert_eq!(classify(-64, 0, 64, 800, opaque, true), None);
        assert_eq!(classify(0, 0, 0, 800, opaque, true), None);
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct PanelBlur {
    pub motion: Vec<(f32, f32)>,
    pub method: crate::config::BlurMethod,
    pub effects: Vec<crate::effects::PanelEffect>,
    pub popup: Option<crate::shell::BlurRegion>,
    pub output_height: i32,
    pub height: i32,
    pub radius: f32,
    pub radii: [f32; 2],
}

impl PanelBlur {
    pub fn rows(&self) -> i32 {
        let bottom = self.popup.map_or(0, |p| p.rect.1 + p.rect.3);
        self.height.max(bottom).clamp(1, self.output_height)
    }

    // When two consumers share a texture, mask each at composition time.
    pub fn filter_radii(&self) -> [f32; 2] {
        if self.popup.is_some() { [0.; 2] } else { self.radii }
    }

    pub fn has_refraction(&self) -> bool {
        self.effects.iter().any(|stage| matches!(stage, crate::effects::PanelEffect::Refraction(..)))
    }

    pub fn first_wave(&self) -> Option<usize> {
        self.effects.iter().position(|stage| matches!(stage, crate::effects::PanelEffect::Wave(_)))
    }

    pub fn same_filter(&self, other: &Self) -> bool {
        self.method == other.method && self.radius == other.radius && self.height == other.height
            && self.popup == other.popup && self.output_height == other.output_height && self.radii == other.radii && self.effects == other.effects
    }

    pub const MAX_LEVELS: usize = 16;

    pub fn pyramid(&self) -> Option<(usize, f32)> {
        (self.method == crate::config::BlurMethod::DualKawase && self.radius > 0.)
            .then(|| crate::kawase::configuration(self.radius))
    }

    // A zero-level effect still runs the brightness, opacity and mask pass.
    pub fn pyramid_depths(&self) -> impl Iterator<Item = usize> + '_ {
        self.pyramid().map(|(levels, _)| levels).into_iter()
            .chain(self.effects.iter().filter_map(|stage| match stage {
                crate::effects::PanelEffect::Kawase(p) => Some(p.levels),
                _ => None,
            }))
    }

    fn pyramid_halo(levels: usize) -> i32 {
        if levels == 0 { 0 } else { 6 * (1 << levels.min(Self::MAX_LEVELS)) }
    }

    // Each downsample reads one adjacent texel plus linear interpolation.
    // The return path reads half a texel plus interpolation at each level.
    // Bound their combined support in output pixels, including odd extents.
    pub fn footprint(&self) -> f32 {
        match self.pyramid() {
            Some((levels, _)) => Self::pyramid_halo(levels) as f32,
            None => self.radius,
        }
    }

    // The lens band never exceeds half the shorter panel dimension.
    // Quartz bends by at most one band. The Snell profile normalizes at
    // x=0.05, where the squircle height already exceeds 0.65 and the
    // refracted slope is maximal. Two bands safely cover its height ratio.
    pub const SNELL_BOUND: f32 = 2.;

    fn glass_halo(&self, glass: &crate::pipeline::Refraction) -> Option<i32> {
        // Zoom is centered on the whole output, including its unseen rows.
        if glass.backdrop_zoom != 1. { return None; }
        let band = self.height as f32 * 0.5;
        let bend = if glass.refraction_style > 0.001 { Self::SNELL_BOUND } else { 1. };
        let dispersion = 1. + 0.9 * glass.rgb_fringing;
        let shift = band * 1.4 * glass.strength * bend * dispersion;
        let glow = if glass.edge_glow > 0.001 { band * 1.8 } else { 0. };
        // At unit zoom, mirroring at the origin cannot increase reach.
        // Leave room for linear sampling and the shader's 1.5 px inset.
        Some(shift.max(glow).ceil() as i32 + 3)
    }

    // A compact pair moves each pixel within its block. Standalone scaling
    // and fractional blends can instead depend on a distant output row.
    pub fn local_halo(&self) -> Option<i32> {
        // A displaced sample can reach anywhere on the desktop.
        if self.first_wave().is_some() { return None; }
        let mut halo = 0;
        for stage in &self.effects {
            if let crate::effects::PanelEffect::Kawase(p) = stage {
                halo += Self::pyramid_halo(p.levels);
            } else if let crate::effects::PanelEffect::Refraction(p, _) = stage {
                halo += self.glass_halo(p)?;
            } else if matches!(stage, crate::effects::PanelEffect::Derivative(_)) {
                halo += 1;
            } else if let crate::effects::PanelEffect::Scale { factor, mode, compact, .. } = stage {
                if !compact { return None; }
                if mode.is_some() { halo += factor - 1; }
            }
        }
        Some(halo)
    }

    // Resolve dependencies backwards in GLES bottom-origin pixel coordinates.
    // Entry zero is the base filter output, followed by each stage's output.
    pub fn pass_heights(&self) -> Vec<i32> {
        let mut rows = self.rows();
        let mut heights = vec![rows; self.effects.len() + 1];
        for (i, stage) in self.effects.iter().enumerate().rev() {
            if matches!(stage, crate::effects::PanelEffect::Wave(_)) {
                rows = self.output_height;
            } else if let crate::effects::PanelEffect::Refraction(p, _) = stage {
                rows = (rows + self.glass_halo(p).unwrap_or(self.output_height)).min(self.output_height);
            } else if let crate::effects::PanelEffect::Kawase(p) = stage {
                rows = (rows + Self::pyramid_halo(p.levels)).min(self.output_height);
            } else if let crate::effects::PanelEffect::Derivative(p) = stage {
                // The forward difference only samples above and to the right.
                if p.operation != 0 { rows = (rows + 1).min(self.output_height); }
            } else if let crate::effects::PanelEffect::Scale { factor, mode, compact, .. } = stage {
                rows = if !compact {
                    self.output_height
                } else if mode.is_none() {
                    (self.output_height - 1) / factor - (self.output_height - rows) / factor + 1
                } else {
                    self.output_height - ((self.output_height - 1) / factor + 1 - rows) * factor
                };
            }
            heights[i] = rows;
        }
        heights
    }
}

#[test]
fn glass_damage_bounds_cover_ordered_input_rows() {
    use crate::effects::PanelEffect;
    let mut glass = crate::pipeline::Refraction {
        blur_radius: 0., texture_repeat: 1, ..Default::default()
    };
    let mut panel = PanelBlur {
        motion: Vec::new(), method: crate::config::BlurMethod::Gaussian, radius: 8.,
        output_height: 800, height: 40, popup: None, radii: [0.; 2],
        effects: vec![PanelEffect::Refraction(glass.clone(), 1.25)],
    };
    // Default glow reaches 1.8 half-heights. A second lens can displace
    // each channel by up to 2 * 1.4 * 1.9 half-heights before interpolation.
    assert_eq!(panel.local_halo(), Some(39));
    assert_eq!(panel.pass_heights(), [79, 40]);
    glass.refraction_style = 1.;
    glass.rgb_fringing = 1.;
    panel.effects.push(PanelEffect::Refraction(glass.clone(), 1.25));
    assert_eq!(panel.local_halo(), Some(149));
    assert_eq!(panel.pass_heights(), [189, 150, 40]);
    glass.backdrop_zoom = 0.9;
    panel.effects[1] = PanelEffect::Refraction(glass, 1.25);
    assert_eq!(panel.local_halo(), None);
    assert_eq!(panel.pass_heights(), [800, 800, 40]);
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct PanelGradient {
    pub height: i32,
    pub radii: [f32; 2],
    pub bottom: bool,
    pub color: [u8; 4],
}

/// Visible attachments in paint order. A proven opaque root or an
/// explicit black backing must initialize each repaired pixel. Storage
/// may vary by layer; the retained damage never owns an attachment.
/// The original scene remains intact in case the worker must fall back.
pub(crate) struct SampledScene {
    pub output_size: Size<i32, Physical>,
    pub backdrop: SampledBackdrop,
    pub layers: Vec<SampledLayer>,
    pub panel: Option<(Rectangle<i32, Physical>, u64)>,
    pub fullscreen: bool,
    pub panel_covers_gap: bool,
    // First filter serves the panel or both crops. The second is popup-only.
    pub filters: [Option<PanelBlur>; 2],
    pub gradient: Option<PanelGradient>,
    pub focus: Option<(crate::shell_ui::rounded::Rounded, f64)>,
    pub wallpaper: Option<crate::wallpaper::Background>,
}

/// Application-declared coverage is snapshot state, not texture state. Only
/// trust complete coverage, in the destination's logical coordinates. The
/// subtraction budget bounds work on highly fragmented client regions.
fn fully_covered(size: Size<i32, Logical>, regions: &[Rectangle<i32, Logical>]) -> bool {
    let target = Rectangle::from_size(size);
    if target.is_empty() || regions.is_empty() {
        return false;
    }
    if regions.iter().any(|region| region.contains_rect(target)) {
        return true;
    }
    regions.len() <= 16 && target.subtract_rects(regions.iter().copied()).is_empty()
}

#[test]
fn opaque_root_requires_a_complete_bounded_union() {
    let size = (1024, 512).into();
    let rect = |x, y, w, h| Rectangle::new((x, y).into(), (w, h).into());
    let left = rect(0, 0, 512, 512);
    let right = rect(512, 0, 512, 512);
    assert!(fully_covered(size, &[left, right]));
    assert!(fully_covered(size, &[rect(-5, -1, 1030, 513)]));
    assert!(!fully_covered(size, &[]));
    assert!(!fully_covered(size, &[left, left]));
    assert!(!fully_covered(size, &[left, rect(513, 0, 511, 512)]));
    assert!(!fully_covered(
        size,
        &[left, rect(512, 0, 512, 511), rect(512, 511, 511, 1)]
    ));
    let strips: Vec<_> = (0..32).map(|i| rect(i * 32, 0, 32, 512)).collect();
    assert!(!fully_covered(size, &strips));
}

/// The worker probes sampling preferences only for formats the scene can retain.
pub(crate) const SAMPLED_PRIME_FORMATS: [Fourcc; 4] = [
    Fourcc::Xrgb8888,
    Fourcc::Argb8888,
    Fourcc::Xbgr8888,
    Fourcc::Abgr8888,
];

/// Full device- and plane-specific checks remain on the rendering worker.
fn sampleable_layout(layout: &Dmabuf) -> bool {
    layout.flags().is_empty()
        && SAMPLED_PRIME_FORMATS.contains(&layout.format().code)
        && layout.format().modifier != Modifier::Invalid
        && (1..=4).contains(&layout.num_planes())
        && layout.offsets().next() == Some(0)
}

impl ClientScene {
    /// Walk the same front-to-back stack as GLES, including each window's
    /// popups. Retain the original trees for fallback on any failed import.
    pub(crate) fn sampled_stack(
        &self,
        windows: &[crate::window_switcher::SavedWindow],
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
        allow_black: bool,
        panel: Option<(Rectangle<i32, Physical>, u64)>,
    ) -> Option<SampledScene> {
        if windows.iter().any(|(w, _)| !self.0.contains_key(w)) {
            return None;
        }
        let trees = windows.iter().flat_map(|(window, location)| {
            let content = &self.0[window];
            let origin = (*location - content.geometry_origin).to_physical_precise_round(scale);
            content.trees(scale).map(move |(offset, tree)| (origin + offset, tree))
        });
        SampledScene::capture_trees(None, trees, logical, pixels, scale, allow_black, panel)
    }

    pub(crate) fn fullscreen_sampled(
        &self,
        window: &Window,
        location: Point<i32, Logical>,
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
        allow_black: bool,
    ) -> Option<SampledScene> {
        let content = self.0.get(window)?;
        // Keep the surface origin separate from each local rectangle and
        // popup offset, just as PreparedClients::elements does for GLES.
        let origin = (location - content.geometry_origin).to_physical_precise_round(scale);
        SampledScene::capture_trees(
            Some(window.toplevel()?.wl_surface()),
            content
                .trees(scale)
                .map(|(offset, tree)| (origin + offset, tree)),
            logical,
            pixels,
            scale,
            allow_black,
            None,
        )
    }
}

impl SampledScene {
    const LAYER_LIMIT: usize = 16;
    // Reserve background, gradient, panel and popup composites plus two slots for a 64-byte focus outline.
    const FILTER_LIMIT: usize = 2 * PanelBlur::MAX_LEVELS * (1 + crate::effects::PANEL_EFFECT_LIMIT)
        + 3 * crate::effects::PANEL_EFFECT_LIMIT; // 128-byte glass pass after each optional preblur
    // Output-relative popup stages need at most two records (pixelize)
    // after the base pyramid. Surface-relative effects still use GLES.
    const POPUP_LIMIT: usize = 2 * PanelBlur::MAX_LEVELS + 2 * crate::effects::PANEL_EFFECT_LIMIT;
    pub(crate) const INSTANCE_LIMIT: usize = Self::LAYER_LIMIT + 7 + Self::FILTER_LIMIT + Self::POPUP_LIMIT;

    pub(crate) fn staged(&self) -> impl Iterator<Item = &SampledLayer> {
        self.layers.iter().filter(|layer| layer.staged())
    }

    #[cfg(test)]
    pub(crate) fn capture(
        root: &WlSurface,
        tree: &SurfaceTreeSnapshot,
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
    ) -> Option<Self> {
        Self::capture_trees(
            Some(root),
            std::iter::once(((0, 0).into(), tree)),
            logical,
            pixels,
            scale,
            false,
            None,
        )
    }

    fn capture_trees<'a>(
        root: Option<&WlSurface>,
        trees: impl Iterator<Item = (Point<i32, Physical>, &'a SurfaceTreeSnapshot)>,
        logical: Size<i32, Logical>,
        pixels: Size<i32, Physical>,
        scale: f64,
        allow_black: bool,
        panel: Option<(Rectangle<i32, Physical>, u64)>,
    ) -> Option<Self> {
        if logical != pixels.to_f64().to_logical(scale).to_i32_ceil() {
            return None;
        }
        let output = Rectangle::from_size(pixels);
        let mut coverage = Coverage::new(pixels);
        let mut layers = Vec::new();
        let mut backdrop = None;
        // WindowContent::trees supplies popup-first stacking and the physical
        // window-geometry offsets used by the GLES fallback. Round each local
        // rectangle before adding that separately rounded tree origin.
        let visible = trees.flat_map(|(offset, tree)| {
            tree.surfaces()
                .zip(tree.destinations())
                .zip(tree.buffer_views())
                .map(move |((surface, rect), view)| (surface, rect, view, offset))
        });
        for (surface, rect, view, offset) in visible {
            let primary = Some(surface) == root;
            let mut bounds = physical_bounds(rect.loc, rect.size, scale);
            bounds.loc += offset;
            if !primary && (bounds.is_empty() || !coverage.visible(bounds.to_f64())) {
                continue;
            }
            // Bound descriptors independently of the total upload byte budget.
            if layers.len() >= Self::LAYER_LIMIT {
                return None;
            }
            // Preserve fractional viewport edges. The worker checks whether the
            // actual image or modifier supports the required linear sampler.
            let source = view.source;
            if source.is_empty()
                || !Rectangle::from_size(view.dimensions.to_f64()).contains_rect(source)
                || !(0.0..=1.0).contains(&view.opacity)
            {
                return None;
            }
            let (storage, opaque) = if let Ok(pixel) =
                smithay::wayland::single_pixel_buffer::get_single_pixel_buffer(view.buffer)
            {
                if view.dimensions != (1, 1).into() {
                    return None;
                }
                (LayerStorage::Solid(pixel.rgba32f()), !pixel.has_alpha())
            } else if let Ok(layout) = smithay::wayland::dmabuf::get_dmabuf(view.buffer) {
                if !sampleable_layout(layout) || layout.size() != view.dimensions {
                    return None;
                }
                (
                    LayerStorage::Prime(layout.clone()),
                    !has_alpha(layout.format().code),
                )
            } else {
                with_buffer_contents(view.buffer, |_, _, info| {
                    let xrgb = info.format == Format::Xrgb8888;
                    ((xrgb || info.format == Format::Argb8888)
                        && (info.width, info.height) == view.dimensions.into())
                    .then_some((LayerStorage::Shm, xrgb))
                })
                .ok()??
            };
            // Replace the entire backdrop only if opacity is proved. A filtered
            // crop may sample outside the promised region. Full raster sampling
            // is safe at any scale because our samplers clamp to the edge.
            let opaque = opaque
                || ((primary || root.is_none())
                    && !matches!(storage, LayerStorage::Solid(_))
                    && (source == Rectangle::from_size(view.dimensions.to_f64())
                        || aligned_source(source, view.transform, bounds).is_some())
                    && fully_covered(rect.size, view.opaque_regions));
            let covers = opaque && view.opacity == 1.;
            if primary {
                backdrop = Some(SampledBackdrop::classify(
                    bounds,
                    output,
                    covers,
                    allow_black,
                )?);
            }
            // A centered opaque root can hide a sibling inside its rectangle
            // while leaving another visible in the margins.
            if covers {
                coverage.add(bounds);
            }
            let layer = SampledLayer {
                buffer: view.buffer.clone(),
                storage,
                surface: Id::from_wayland_resource(surface),
                damage: view.damage.clone(),
                opaque,
                raster: view.dimensions,
                source,
                transform: view.transform,
                opacity: view.opacity,
                bounds,
            };
            layers.push(layer);
            if root.is_none() && covers && !coverage.visible(output.to_f64()) {
                // A union of opaque tiles hides wallpaper too. The sample
                // pipeline needs a full first draw even for a tiled output.
                backdrop = Some(if bounds.contains_rect(output) {
                    SampledBackdrop::Replaced
                } else {
                    SampledBackdrop::Blended
                });
                break;
            }
            if primary && backdrop == Some(SampledBackdrop::Replaced) {
                break;
            }
            // A smaller or translucent root can leave subsurfaces visible below it.
        }
        let mut panel_covers_gap = false;
        if root.is_none() && backdrop.is_none() {
            if allow_black {
                backdrop = Some(SampledBackdrop::Blended);
            } else {
                if let Some((bounds, _)) = panel {
                    coverage.add(bounds);
                    panel_covers_gap = !coverage.visible(output.to_f64());
                }
                backdrop = Some(SampledBackdrop::Wallpaper);
            }
        }
        layers.reverse();
        Some(Self {
            output_size: pixels,
            panel,
            fullscreen: root.is_some(),
            panel_covers_gap,
            gradient: None,
            focus: None,
            filters: Default::default(),
            wallpaper: None,
            backdrop: backdrop?,
            layers,
        })
    }
}
