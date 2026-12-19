//! Damage and output-buffer repair between confirmed session-lock frames.
use super::{Done, Error, Render};
use crate::{
    output_color::OutputColor,
    output_damage::{DamageHistory, DamageSet, MAX_DAMAGE_RECTS, Region},
    profiling::FrameOrigin,
    session_lock::LockUpdate,
};
use smithay::{
    backend::renderer::{
        Frame, Renderer, Texture,
        element::{
            Element, Kind, RenderElement,
            surface::{SurfaceTreeSnapshot, WaylandSurfaceRenderElement, WaylandSurfaceTexture},
        },
        gles::{GlesError, GlesFrame, GlesRenderer, ffi},
        utils::draw_render_elements_in_damage,
    },
    utils::{Physical, Scale, Size, Transform},
};
use std::time::Instant;

type SurfaceElement = WaylandSurfaceRenderElement<GlesRenderer>;

#[derive(Clone, Copy)]
pub(super) enum Pass {
    Offline,
    Locked(LockUpdate),
}

/// A driver can retire the scanout route before its unplug notification is handled.
pub(super) fn unavailable_output(error: &(dyn std::error::Error + 'static)) -> bool {
    error.downcast_ref::<std::io::Error>()
        .and_then(std::io::Error::raw_os_error)
        .is_some_and(|code| matches!(code, libc::ENODEV | libc::ENOENT | libc::EINVAL | libc::EPIPE))
}

#[derive(Default)]
pub(super) struct LockFrames {
    previous: Option<Vec<SurfaceElement>>,
    history: DamageHistory,
}

impl LockFrames {
    fn changed(&self, current: &[SurfaceElement], scale: Scale<f64>, output: Region) -> DamageSet {
        let Some(previous) = &self.previous else {
            return output.into();
        };
        let mut changed = DamageSet::default();
        let mut add = |region: Region| {
            if let Some(clipped) = region.intersection(output) {
                changed.add(clipped);
            }
        };
        // Retain matching layers at both ends. Adding a child above an otherwise
        // unchanged fullscreen root must not invalidate the root's full bounds.
        let shared = |current: &SurfaceElement, old: &SurfaceElement| current.id() == old.id();
        let prefix = current
            .iter()
            .zip(previous)
            .take_while(|(n, o)| shared(n, o))
            .count();
        let tail = current[prefix..]
            .iter()
            .rev()
            .zip(previous[prefix..].iter().rev())
            .take_while(|(n, o)| shared(n, o))
            .count();
        let new_end = current.len() - tail;
        let old_end = previous.len() - tail;
        for (new, old) in current[..prefix]
            .iter()
            .zip(&previous[..prefix])
            .chain(current[new_end..].iter().zip(&previous[old_end..]))
        {
            let bounds = new.geometry(scale);
            if new.same_mapping(old) {
                for mut rect in new.damage_since(scale, Some(old.current_commit())) {
                    rect.loc += bounds.loc;
                    add(rect);
                }
            } else {
                add(old.geometry(scale));
                add(bounds);
            }
        }
        // A stack change can reveal content under either footprint.
        for element in current[prefix..new_end]
            .iter()
            .chain(&previous[prefix..old_end])
        {
            add(element.geometry(scale));
        }
        changed
    }
}

fn clear_background(frame: &mut GlesFrame<'_, '_>, output: Region, repair: &[Region]) -> Result<(), GlesError> {
    if repair != [output] {
        return frame.clear([0., 0., 0., 1.].into(), repair);
    }
    // render() set the scissor to the full framebuffer. A color clear fills
    // it without running a fragment shader on the first secure frame.
    frame.with_context(|gl| unsafe {
        let mut previous = [0.; 4];
        gl.GetFloatv(ffi::COLOR_CLEAR_VALUE, previous.as_mut_ptr());
        gl.ClearColor(0., 0., 0., 1.);
        gl.Clear(ffi::COLOR_BUFFER_BIT);
        gl.ClearColor(previous[0], previous[1], previous[2], previous[3]);
    })
}

// Alpha-less storage or an exact protocol maximum can replace the lock
// backdrop. A client's opaque region or an f32 rounded to 1.0 cannot.
fn covers_backdrop(element: &SurfaceElement) -> bool {
    element.alpha() == 1.0 && match element.texture() {
        WaylandSurfaceTexture::Texture(tex) => tex.format().is_some_and(|format| {
            !smithay::backend::allocator::format::has_alpha(format)
        }),
        WaylandSurfaceTexture::SolidColor(_) =>
            smithay::wayland::single_pixel_buffer::get_single_pixel_buffer(element.buffer())
                .is_ok_and(|pixel| !pixel.has_alpha()),
    }
}

fn draw_repaired_tree(
    frame: &mut GlesFrame<'_, '_>,
    output: Region,
    scale: Scale<f64>,
    repair: &DamageSet,
    elements: &[SurfaceElement],
    complete: bool,
) -> Result<(), GlesError> {
    let damage = repair.as_slice();
    let mut front = elements;
    // A format with guaranteed opaque pixels can initialize the repair itself.
    // The client's declared opaque region is only a hint for an alpha buffer.
    let backdrop = complete.then(|| elements.iter().position(|element| {
        let geometry = element.geometry(scale);
        covers_backdrop(element) && damage.iter().all(|r| geometry.contains_rect(*r))
            && !element.src().is_empty()
    })).flatten();
    if let Some(index) = backdrop {
        let base = &elements[index];
        let bounds = base.geometry(scale);
        let local: arrayvec::ArrayVec<_, MAX_DAMAGE_RECTS> = damage.iter()
            .map(|r| Region::new(r.loc - bounds.loc, r.size))
            .collect();
        base.draw(frame, base.src(), bounds, &local, &[], None)?;
        front = &elements[..index];
    } else {
        clear_background(frame, output, damage)?;
    }
    draw_render_elements_in_damage::<GlesRenderer, _, _>(frame, scale, front, damage)
}

impl Render {
    pub(super) fn draw_session_surface(
        &mut self,
        surface: Option<&SurfaceTreeSnapshot>,
        pass: Pass,
        size: Size<i32, Physical>,
        scale: f64,
        temperature: Option<u16>,
        origin: FrameOrigin,
        done: &mut Done,
    ) -> Result<(), Error> {
        let start = self.trace.as_ref().map(|_| Instant::now());
        let output = Region::from_size(size);
        let color = OutputColor::new(100, temperature);
        let adjustment = self.backend.display_adjustment(color);
        let retained_output = self.backend.retains_composition(size);
        if let Some(timer) = &mut self.gpu_trace {
            timer.begin(self.backend.renderer());
        }
        let (gpu, mut target) = self.backend.bind(size)?;
        let elements = surface
            .map(|tree| {
                tree.render_elements(gpu, (0, 0).into(), scale.into(), 1., Kind::Unspecified)
            })
            .unwrap_or_default();
        let complete = surface.is_none_or(|tree| tree.mapped_count() == elements.len());
        let damage = if matches!(pass, Pass::Locked(LockUpdate::Surface)) && complete && !self.force_full_composition {
            self.lock_frames.changed(&elements, scale.into(), output)
        } else {
            output.into()
        };
        let prepared = start.map(|_| Instant::now());
        let submitted = !damage.as_slice().is_empty();
        let repair = if submitted {
            if let Some(timer) = &mut self.gpu_trace {
                timer.mark(gpu, 1);
            }
            let mut frame = gpu.render(&mut target, size, Transform::Flipped180)?;
            let age = if retained_output {
                Some(1)
            } else {
                frame.surface_buffer_age()
            };
            let repair = self.lock_frames.history.repair(&damage, age, output);
            draw_repaired_tree(&mut frame, output, scale.into(), &repair, &elements, complete)?;
            if let Some(timer) = &self.gpu_trace {
                frame.with_context(|gl| timer.mark_bound(gl, 2))?;
            }
            if adjustment.is_none() {
                color.draw(&mut frame, output, repair.as_slice())?;
            }
            drop(frame.finish()?);
            if let Some(timer) = &mut self.gpu_trace {
                timer.mark(gpu, 3);
            }
            repair
        } else {
            // Every changed footprint was outside the output. The current image
            // already represents this tree; keep the real swap history intact.
            DamageSet::default()
        };
        drop(target);
        let rendered = start.map(|_| Instant::now());
        if submitted {
            done.cost.flip_wait = if matches!(pass, Pass::Locked(LockUpdate::Full)) {
                self.backend.submit_lock(damage.as_slice(), adjustment)?
            } else {
                self.backend.submit(damage.as_slice(), false, adjustment)?
            };
            done.callback_clock = self.backend.submitted_clock();
            if let (Some(timer), Some(trace)) = (&mut self.gpu_trace, &self.trace) {
                timer.submitted(trace.next_id());
            }
        }
        if matches!(pass, Pass::Locked(_)) {
            done.presented_lock_tree = Some(complete);
        }
        if let (Some(trace), Some(start), Some(prepared), Some(rendered)) =
            (&mut self.trace, start, prepared, rendered)
            && let Err(error) = trace.record(
                origin,
                match pass {
                    Pass::Locked(_) => "lock",
                    Pass::Offline => "offline",
                },
                self.output.current_mode().map_or(60_000, |m| m.refresh),
                scale,
                submitted,
                [start, prepared, rendered, rendered],
                [damage.pixels(), repair.pixels()],
                &[],
                Default::default(),
                Default::default(),
            )
        {
            eprintln!("Could not record lock frame: {error}");
            self.stop_trace();
        }
        self.lock_frames.previous = complete.then_some(elements);
        if submitted {
            self.lock_frames.history.presented(damage);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::unavailable_output;
    use std::io::Error;

    #[test]
    #[ignore = "requires a GLES device"]
    fn full_and_partial_clears_preserve_pixels_and_clear_color() {
        use super::*;
        use smithay::backend::{
            allocator::Fourcc,
            egl::{EGLContext, EGLDevice, EGLDisplay},
            renderer::{Bind, ExportMem, Offscreen, Texture},
        };
        let mut gpu = EGLDevice::enumerate().unwrap().find_map(|device| {
            let display = unsafe { EGLDisplay::new(device) }.ok()?;
            let context = EGLContext::new(&display).ok()?;
            unsafe { GlesRenderer::new(context) }.ok()
        }).expect("GLES device");
        let size = (13, 7).into();
        let output = Region::from_size(size);
        let part = Region::new((3, 1).into(), (4, 2).into());
        let mut texture: smithay::backend::renderer::gles::GlesTexture =
            gpu.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into()).unwrap();
        for repair in [&[part][..], &[output][..]] {
            let mut expected = Vec::new();
            for reference in [true, false] {
                {
                    let mut target = gpu.bind(&mut texture).unwrap();
                    let mut frame = gpu.render(&mut target, size, Transform::Flipped180).unwrap();
                    frame.clear([0., 1., 0., 1.].into(), &[output]).unwrap();
                    let old = [0.5, 0.25, 0.75, 0.];
                    frame.with_context(|gl| unsafe { gl.ClearColor(old[0], old[1], old[2], old[3]); }).unwrap();
                    if reference {
                        frame.clear([0., 0., 0., 1.].into(), repair).unwrap();
                    } else {
                        clear_background(&mut frame, output, repair).unwrap();
                    }
                    let mut current = [0.; 4];
                    frame.with_context(|gl| unsafe { gl.GetFloatv(ffi::COLOR_CLEAR_VALUE, current.as_mut_ptr()); }).unwrap();
                    assert_eq!(old, current);
                    drop(frame.finish().unwrap());
                }
                let map = gpu.copy_texture(&texture, smithay::utils::Rectangle::from_size(texture.size()), Fourcc::Abgr8888).unwrap();
                let pixels = gpu.map_texture(&map).unwrap();
                if reference {
                    expected.extend_from_slice(pixels);
                    let black = pixels.chunks_exact(4).filter(|p| *p == [0, 0, 0, 255]).count();
                    assert_eq!(black, (repair[0].size.w * repair[0].size.h) as usize);
                } else {
                    assert_eq!(pixels, expected);
                }
            }
        }
    }

    #[test]
    #[ignore = "uses private Wayland and offscreen GLES"]
    fn opacity_only_changes_repair_lock_content_over_black() {
        check_lock_opacity(None);
    }

    #[test]
    #[ignore = "uses private Wayland and offscreen GLES"]
    fn solid_lock_background_requires_exact_alpha_and_repairs_against_black() {
        for alpha in [u32::MAX, u32::MAX - 1, 0x8000_0000] {
            check_lock_opacity(Some(alpha));
        }
    }

    fn check_lock_opacity(solid_alpha: Option<u32>) {
        use super::*;
        use smithay::backend::{
            allocator::Fourcc,
            renderer::{Bind, ExportMem, Offscreen, gles::GlesTexture},
        };
        let mut gpu = crate::presentation::test_gpu(true);
        let size = (16, 12).into();
        let output = Region::from_size(size);
        let mut texture: GlesTexture = gpu.create_buffer(Fourcc::Abgr8888, (16, 12).into()).unwrap();
        let mut history = LockFrames::default();
        crate::client_sync::tests::with_opacity_surface(solid_alpha, |tree, opacity, changed| {
            let elements = tree.render_elements(
                &mut gpu, (0, 0).into(), 1.0.into(), 1., Kind::Unspecified,
            );
            assert_eq!(elements.len(), 1);
            assert_eq!(covers_backdrop(&elements[0]),
                opacity == 1. && solid_alpha.unwrap_or(u32::MAX) == u32::MAX);
            let repair = history.changed(&elements, 1.0.into(), output);
            if changed {
                assert_eq!(repair.as_slice(), &[output]);
                let mut target = gpu.bind(&mut texture).unwrap();
                let mut frame = gpu.render(&mut target, size, Transform::Flipped180).unwrap();
                // A stale, bright green output must never bleed through.
                frame.clear([0., 1., 0., 1.].into(), &[output]).unwrap();
                draw_repaired_tree(&mut frame, output, 1.0.into(), &repair, &elements, true).unwrap();
                drop(frame.finish().unwrap());
            } else {
                assert!(repair.as_slice().is_empty());
            }
            let bounds = smithay::utils::Rectangle::from_size(texture.size());
            let map = gpu.copy_texture(&texture, bounds, Fourcc::Abgr8888).unwrap();
            let pixels = gpu.map_texture(&map).unwrap();
            let coverage = if solid_alpha == Some(0x8000_0000) { 0.5 } else { 1. };
            let [r, g, b] = [224., 64., 32.].map(|c| (c * opacity * coverage) as u8);
            assert_eq!(pixels.len(), 16 * 12 * 4);
            for pixel in pixels.chunks_exact(4) {
                assert_eq!(pixel, [r, g, b, 255], "lock opacity {opacity}");
            }
            history.previous = Some(elements);
        });
    }

    #[test]
    fn only_a_missing_route_is_recoverable_when_blanking() {
        assert!(unavailable_output(&Error::from_raw_os_error(libc::ENODEV)));
        assert!(unavailable_output(&Error::from_raw_os_error(libc::EINVAL)));
        assert!(!unavailable_output(&Error::from_raw_os_error(libc::EIO)));
        assert!(!unavailable_output(&Error::from_raw_os_error(libc::ETIMEDOUT)));
        assert!(!unavailable_output(&Error::other("renderer failure")));
    }
}
