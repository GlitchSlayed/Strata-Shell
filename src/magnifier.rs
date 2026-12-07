//! GPU viewport following the pointer. Keeping the pointer fixed in output coordinates
//! allows the point beneath the cursor to remain the input target at every zoom level.
use crate::output_damage::{DamageSet, Region};
use gio::prelude::*;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Frame, Offscreen, Renderer, Texture,
            gles::{GlesError, GlesFrame, GlesRenderer, GlesTarget, GlesTexture},
        },
    },
    utils::{Buffer, Physical, Rectangle, Size, Transform},
};

use std::{cell::Cell, rc::Rc};

const ENABLED: &str = "screen-magnifier-enabled";
const FACTOR: &str = "mag-factor";

pub struct Preferences {
    apps: Option<gio::Settings>,
    zoom: Option<gio::Settings>,
    enabled: Rc<Cell<bool>>,
    factor: Rc<Cell<f64>>,
}
fn settings(id: &str, key: &str) -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(id, true)?;
    schema
        .has_key(key)
        .then(|| gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None))
}
impl Default for Preferences {
    fn default() -> Self {
        Self::new(
            settings("org.gnome.desktop.a11y.applications", ENABLED),
            settings("org.gnome.desktop.a11y.magnifier", FACTOR),
        )
    }
}
impl Preferences {
    fn new(apps: Option<gio::Settings>, zoom: Option<gio::Settings>) -> Self {
        let enabled = Rc::new(Cell::new(false));
        let factor = Rc::new(Cell::new(2.0));
        if let Some(s) = &apps {
            let observed = enabled.clone();
            s.connect_changed(Some(ENABLED), move |settings, key| {
                observed.set(settings.boolean(key))
            });
            enabled.set(s.boolean(ENABLED));
        }
        if let Some(s) = &zoom {
            let observed = factor.clone();
            s.connect_changed(Some(FACTOR), move |settings, key| {
                observed.set(settings.double(key))
            });
            factor.set(s.double(FACTOR));
        }
        Self {
            apps,
            zoom,
            enabled,
            factor,
        }
    }

    pub fn factor(&self) -> f64 {
        if self.enabled.get() {
            self.factor.get().clamp(1., 20.)
        } else {
            1.
        }
    }

    pub fn shortcut(&mut self, action: &str) {
        // A shortcut can arrive before the notification for an external settings edit.
        if let Some(s) = &self.apps {
            self.enabled.set(s.boolean(ENABLED));
        }
        if let Some(s) = &self.zoom {
            self.factor.set(s.double(FACTOR));
        }
        let enabled = if action == "magnifier" {
            !self.enabled.get()
        } else {
            let step = if action.ends_with("-in") {
                2.0_f64.sqrt()
            } else {
                1.0 / 2.0_f64.sqrt()
            };
            let factor = (self.factor() * step).clamp(1., 20.);
            if let Some(s) = &self.zoom {
                let _ = s.set_double(FACTOR, factor);
                self.factor.set(s.double(FACTOR));
            } else {
                self.factor.set(factor);
            }
            factor > 1.
        };
        if let Some(s) = &self.apps {
            let _ = s.set_boolean(ENABLED, enabled);
            self.enabled.set(s.boolean(ENABLED));
        } else {
            self.enabled.set(enabled);
        }
    }
}

/// Top-left physical scene coordinates shared by damage projection and GLES sampling.
pub struct Viewport {
    pub output: Region,
    crop: Rectangle<f64, Physical>,
    factor: f64,
}

impl Viewport {
    pub fn new(size: Size<i32, Physical>, factor: f64, focus: (f64, f64)) -> Self {
        let (w, h) = (f64::from(size.w), f64::from(size.h));
        let origin = (
            focus.0.clamp(0., w) * (1. - 1. / factor),
            focus.1.clamp(0., h) * (1. - 1. / factor),
        );
        Self {
            output: Region::from_size(size),
            crop: Rectangle::new(origin.into(), (w / factor, h / factor).into()),
            factor,
        }
    }

    fn source(&self) -> Rectangle<f64, Buffer> {
        Rectangle::new(
            (
                self.crop.loc.x,
                f64::from(self.output.size.h) - self.crop.loc.y - self.crop.size.h,
            )
                .into(),
            (self.crop.size.w, self.crop.size.h).into(),
        )
    }

    /// Copy an already composed, opaque desktop through this viewport.
    pub fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        texture: &GlesTexture,
        repair: &[Region],
    ) -> Result<(), GlesError> {
        frame.render_texture_from_to(
            texture,
            self.source(),
            self.output,
            repair,
            std::slice::from_ref(&self.output),
            Transform::Flipped180,
            1.,
            None,
            &[],
        )
    }

    pub fn project(&self, scene: &DamageSet) -> DamageSet {
        if self.factor == 1. {
            return scene.clone();
        }
        let mut output = DamageSet::default();
        for rect in scene.as_slice() {
            // Linear sampling can read a neighboring texel. Round outwards and
            // clip in floating point before converting back to output pixels.
            let span = |start: i32, length: i32, origin: f64, limit: i32| {
                let first = ((f64::from(start) - 1. - origin) * self.factor).floor();
                let end =
                    ((f64::from(start) + f64::from(length) + 1. - origin) * self.factor).ceil();
                (
                    first.clamp(0., f64::from(limit)) as i32,
                    end.clamp(0., f64::from(limit)) as i32,
                )
            };
            let (x, right) = span(rect.loc.x, rect.size.w, self.crop.loc.x, self.output.size.w);
            let (y, bottom) = span(rect.loc.y, rect.size.h, self.crop.loc.y, self.output.size.h);
            output.add(Region::new((x, y).into(), (right - x, bottom - y).into()));
        }
        output
    }
}

#[derive(Default)]
pub struct Lens {
    texture: Option<GlesTexture>,
}
impl Lens {
    pub fn target(
        &mut self,
        renderer: &mut GlesRenderer,
        size: Size<i32, Physical>,
    ) -> Result<&mut GlesTexture, smithay::backend::renderer::gles::GlesError> {
        if self
            .texture
            .as_ref()
            .is_none_or(|t| t.width() != size.w as u32 || t.height() != size.h as u32)
        {
            self.texture = Some(renderer.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())?);
        }
        Ok(self.texture.as_mut().unwrap())
    }
    pub fn draw(
        &self,
        gpu: &mut GlesRenderer,
        output: &mut GlesTarget<'_>,
        viewport: &Viewport,
    ) -> Result<(), smithay::backend::renderer::gles::GlesError> {
        let rect = viewport.output;
        let mut frame = gpu.render(output, rect.size, Transform::Flipped180)?;
        viewport.draw(&mut frame, self.texture.as_ref().unwrap(), &[rect])?;
        drop(frame.finish()?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_keep_working_without_desktop_schemas() {
        let mut prefs = Preferences::new(None, None);
        assert_eq!(prefs.factor(), 1.);
        prefs.shortcut("magnifier");
        assert_eq!(prefs.factor(), 2.);
        prefs.shortcut("magnifier-zoom-in");
        assert_eq!(prefs.factor(), 2. * 2.0_f64.sqrt());
        prefs.shortcut("magnifier");
        assert_eq!(prefs.factor(), 1.);
    }

    #[test]
    #[ignore = "requires the GNOME accessibility schemas"]
    fn magnifier_observes_initial_values_peer_edits_and_shortcuts() {
        let ctx = gio::glib::MainContext::new();
        ctx.with_thread_default(|| {
            let schemas = gio::SettingsSchemaSource::default().unwrap();
            let backend = gio::memory_settings_backend_new();
            let open = |id| {
                gio::Settings::new_full(&schemas.lookup(id, true).unwrap(), Some(&backend), None)
            };
            let apps = open("org.gnome.desktop.a11y.applications");
            let zoom = open("org.gnome.desktop.a11y.magnifier");
            apps.set_boolean(ENABLED, true).unwrap();
            zoom.set_double(FACTOR, 3.).unwrap();
            let mut prefs = Preferences::new(
                Some(open("org.gnome.desktop.a11y.applications")),
                Some(open("org.gnome.desktop.a11y.magnifier")),
            );
            assert_eq!(prefs.factor(), 3.);
            apps.set_boolean(ENABLED, false).unwrap();
            zoom.set_double(FACTOR, 4.).unwrap();
            while ctx.iteration(false) {}
            assert_eq!(prefs.factor(), 1.);
            prefs.shortcut("magnifier");
            assert!(apps.boolean(ENABLED));
            assert_eq!(prefs.factor(), 4.);
            zoom.set_double(FACTOR, 2.).unwrap();
            prefs.shortcut("magnifier-zoom-in");
            assert_eq!(zoom.double(FACTOR), 2. * 2.0_f64.sqrt());
            while ctx.iteration(false) {}
            assert_eq!(prefs.factor(), zoom.double(FACTOR));
        })
        .unwrap();
    }

    #[test]
    fn projection_includes_bilinear_neighbors_at_fractional_crop_edges() {
        let size = (37, 23).into();
        let dirty = Region::new((17, 9).into(), (5, 7).into());
        for factor in [1., 1.01, 2f64.sqrt(), 2., 8., 20.] {
            for focus in [(-14., 0.), (16.25, 8.75), (37., 58.)] {
                let viewport = Viewport::new(size, factor, focus);
                let mapped = viewport.project(&dirty.into());
                for y in 0..size.h {
                    for x in 0..size.w {
                        let sx = viewport.crop.loc.x + (f64::from(x) + 0.5) / factor;
                        let sy = viewport.crop.loc.y + (f64::from(y) + 0.5) / factor;
                        if sx > 16.5 && sx < 22.5 && sy > 8.5 && sy < 16.5 {
                            assert!(
                                mapped.as_slice().iter().any(|r| r.contains((x, y))),
                                "{factor} at ({x},{y})"
                            );
                        }
                    }
                }
            }
        }
        let viewport = Viewport::new(size, 8., (0., 0.));
        assert!(viewport.project(&dirty.into()).as_slice().is_empty());
        let viewport = Viewport::new(size, 1., (27., 12.));
        assert_eq!(viewport.project(&dirty.into()).as_slice(), &[dirty]);
    }

    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn sparse_magnification_restores_recycled_buffers_across_pans() {
        use crate::output_damage::DamageHistory;
        use smithay::backend::{
            egl::{EGLContext, EGLDevice, EGLDisplay},
            renderer::{Bind, ExportMem},
        };
        let mut gpu = EGLDevice::enumerate()
            .unwrap()
            .find_map(|device| {
                let display = unsafe { EGLDisplay::new(device) }.ok()?;
                let context = EGLContext::new(&display).ok()?;
                unsafe { GlesRenderer::new(context) }.ok()
            })
            .expect("GLES device");
        let whole = Region::from_size((61, 43).into());
        let texture = |gpu: &mut GlesRenderer| -> GlesTexture {
            gpu.create_buffer(Fourcc::Abgr8888, (61, 43).into())
                .unwrap()
        };
        let mut stage = texture(&mut gpu);
        let mut reference = texture(&mut gpu);
        let patches = [
            Region::new((1, 3).into(), (6, 11).into()),
            Region::new((30, 17).into(), (7, 8).into()),
            Region::new((52, 30).into(), (5, 10).into()),
        ];
        let pixels = |gpu: &mut GlesRenderer, tex: &GlesTexture| {
            let map = gpu
                .copy_texture(tex, Rectangle::from_size((61, 43).into()), Fourcc::Abgr8888)
                .unwrap();
            gpu.map_texture(&map).unwrap().to_vec()
        };
        for buffers in 1..=5 {
            let mut ring: Vec<_> = (0..buffers).map(|_| texture(&mut gpu)).collect();
            let mut history = DamageHistory::default();
            let mut submitted = 0;
            let mut visible = [false; 3];
            for i in 0..48 {
                let camera = match i / 12 {
                    0 => (2.0_f64.sqrt(), (17.25, 20.5)),
                    1 => (2., (60., 43.)),
                    2 => (7.5, (0., 0.)),
                    _ => (1., (0., 0.)),
                };
                let viewport = Viewport::new(whole.size, camera.0, camera.1);
                let k = i % patches.len();
                visible[k] = !visible[k];
                {
                    let mut target = gpu.bind(&mut stage).unwrap();
                    let mut frame = gpu
                        .render(&mut target, whole.size, Transform::Flipped180)
                        .unwrap();
                    frame
                        .clear([0.03, 0.09, 0.35, 1.].into(), &[whole])
                        .unwrap();
                    for (&on, patch) in visible.iter().zip(patches) {
                        if on {
                            frame
                                .draw_solid(whole, &[patch], [0.99, 0.83, 0.11, 1.].into())
                                .unwrap();
                        }
                    }
                    drop(frame.finish().unwrap());
                }
                let paint = |gpu: &mut GlesRenderer, tex: &mut GlesTexture, damage: &[Region]| {
                    let mut target = gpu.bind(tex).unwrap();
                    let mut frame = gpu
                        .render(&mut target, whole.size, Transform::Flipped180)
                        .unwrap();
                    viewport.draw(&mut frame, &stage, damage).unwrap();
                    drop(frame.finish().unwrap());
                };
                paint(&mut gpu, &mut reference, &[whole]);
                let damage = if i % 12 == 0 {
                    whole.into()
                } else {
                    viewport.project(&patches[k].into())
                };
                if !damage.as_slice().is_empty() {
                    let age = (submitted >= buffers && i != 31).then_some(buffers);
                    let repair = history.repair(&damage, age, whole);
                    paint(&mut gpu, &mut ring[submitted % buffers], repair.as_slice());
                    history.presented(damage);
                    submitted += 1;
                }
                let got = pixels(&mut gpu, &ring[(submitted - 1) % buffers]);
                let expected = pixels(&mut gpu, &reference);
                assert!(got == expected, "frame {i}, {buffers} buffers");
            }
        }
    }
}
