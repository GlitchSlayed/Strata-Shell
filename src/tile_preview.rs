//! Tile highlights and the Snap Assistant run in the same GLES context as the windows.
use crate::{render_thread::Scene, tiling::Preview, tiling_layout::Area};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Offscreen,
            gles::{
                GlesFrame, GlesPixelProgram, GlesRenderer, GlesTexProgram, GlesTexture, Uniform,
                UniformName, UniformType,
            },
        },
    },
    utils::{Physical, Rectangle, Size, Transform},
};
use std::time::Instant;
type Error = Box<dyn std::error::Error>;
pub(crate) fn window_outline(s: &Scene) -> Option<crate::shell_ui::rounded::Rounded> {
    if let Some(area) = s.cycle_border {
        return Some(crate::shell_ui::rounded::Rounded {
            bounds: (area.loc.x, area.loc.y, area.size.w, area.size.h),
            radius: 0.,
            fill: [0; 4],
            stroke: Some((s.theme.accent, s.theme.switcher.cycle_border_width.clamp(1., 16.))),
        });
    }
    let area = s.focus_border?;
    let options = &s.config.tiling;
    let mut color = s.theme.accent;
    if options.custom_border {
        color[..3].copy_from_slice(&options.border_color);
    }
    Some(crate::shell_ui::rounded::Rounded {
        bounds: (area.loc.x, area.loc.y, area.size.w, area.size.h),
        radius: if options.round_border { 10. } else { 0. },
        fill: [0; 4],
        stroke: Some((color, options.border_width.max(1) as f32)),
    })
}

pub struct Overlay {
    program: GlesPixelProgram,
    preview: Preview,
    focus: Option<Area>,
    cycle: Option<Area>,
    from: Option<Area>,
    selected_at: Instant,
    assistant_at: Instant,
    blurred: Option<GlesTexture>,
    previously_animating: bool,
}
impl Overlay {
    pub fn animating(&self) -> bool {
        self.previously_animating
    }
    pub fn new(gpu: &mut GlesRenderer) -> Result<Self, Error> {
        let program = gpu.compile_custom_pixel_shader(
            include_str!("../assets/shaders/tile-preview.frag"),
            &[
                UniformName::new("color", UniformType::_4f),
                UniformName::new("radius", UniformType::_1f),
                UniformName::new("border", UniformType::_1f),
            ],
        )?;
        Ok(Self::with_program(program))
    }
    pub fn reset_geometry(&mut self) {
        *self = Self::with_program(self.program.clone());
    }
    fn with_program(program: GlesPixelProgram) -> Self {
        Self {
            program,
            preview: Default::default(),
            focus: None,
            cycle: None,
            from: None,
            selected_at: Instant::now(),
            assistant_at: Instant::now(),
            blurred: None,
            previously_animating: false,
        }
    }
    fn phase(at: Instant, ms: i32, s: &Scene) -> f32 {
        if !s.animations_enabled || ms <= 0 {
            1.
        } else {
            1. - (1.
                - (at.elapsed().as_secs_f32() * 1000. * s.config.animation_speed / ms as f32)
                    .min(1.))
            .powi(3)
        }
    }
    fn area(&self, p: f32) -> Option<Area> {
        let dest = self.preview.selected?;
        let start = self.from.unwrap_or(dest);
        let mix = |a: i32, b: i32| (a as f32 + (b - a) as f32 * p).round() as i32;
        Some(Area::new(
            (mix(start.loc.x, dest.loc.x), mix(start.loc.y, dest.loc.y)).into(),
            (
                mix(start.size.w, dest.size.w),
                mix(start.size.h, dest.size.h),
            )
                .into(),
        ))
    }
    pub fn update(
        &mut self,
        gpu: &mut GlesRenderer,
        kawase: &mut Option<crate::kawase::Kawase>,
        scene: &GlesTexture,
        size: Size<i32, Physical>,
        s: &Scene,
        changed: bool,
    ) -> Result<bool, Error> {
        let o = &s.config.tiling;
        let mut redraw = self.preview != s.tiling || self.focus != s.focus_border || self.cycle != s.cycle_border;
        if self.preview.selected != s.tiling.selected {
            self.from = self.area(Self::phase(self.selected_at, o.preview_time, s));
            self.selected_at = Instant::now();
        }
        if self.preview.mini.is_empty() && !s.tiling.mini.is_empty() {
            self.assistant_at = Instant::now();
        }
        if self.preview != s.tiling {
            self.preview = s.tiling.clone();
        }
        self.focus = s.focus_border;
        self.cycle = s.cycle_border;
        let animated = (self.preview.selected.is_some()
            && Self::phase(self.selected_at, o.preview_time, s) < 1.)
            || (!self.preview.mini.is_empty()
                && Self::phase(self.assistant_at, o.snap_time, s) < 1.);
        redraw |= animated || self.previously_animating;
        self.previously_animating = animated;
        if (o.preview_blur && self.preview.selected.is_some())
            || (o.snap_blur && !self.preview.mini.is_empty())
        {
            let fresh = self.blurred.is_none();
            let tex = match &mut self.blurred {
                Some(t) => t,
                None => self
                    .blurred
                    .insert(gpu.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())?),
            };
            if fresh || changed {
                crate::kawase::Kawase::get(kawase,gpu)?.render(gpu, scene, tex, 18.)?;
                redraw = true;
            }
        } else {
            self.blurred = None;
        }
        Ok(redraw)
    }
    pub fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        size: Size<i32, Physical>,
        s: &Scene,
        rounded: &GlesTexProgram,
    ) -> Result<(), Error> {
        let o = &s.config.tiling;
        let accent = s.theme.accent.map(|v| v as f32 / 255.);
        let mut paint = |a: Area,
                         color: [f32; 4],
                         opacity: f32,
                         border: f32,
                         radius: f32,
                         blur: bool|
         -> Result<(), Error> {
            let (x,y,w,h)=crate::output_scale::rect((a.loc.x,a.loc.y,a.size.w,a.size.h),s.scale);
            let a=Area::new((x,y).into(),(w,h).into());
            let radius=radius*s.scale as f32; let border=border*s.scale as f32;
            let r = Rectangle::new((x,y).into(), (w,h).into());
            let damage = Rectangle::from_size(r.size);
            if blur && let Some(t) = &self.blurred {
                frame.render_texture_from_to(
                    t,
                    Rectangle::new(
                        (a.loc.x as f64, (size.h - a.loc.y - a.size.h) as f64).into(),
                        (a.size.w as f64, a.size.h as f64).into(),
                    ),
                    r,
                    &[damage],
                    &[],
                    Transform::Flipped180,
                    opacity,
                    Some(rounded),
                    &[
                        Uniform::new("output_height", size.h as f32),
                        Uniform::new(
                            "region",
                            [
                                a.loc.x as f32,
                                a.loc.y as f32,
                                a.size.w as f32,
                                a.size.h as f32,
                            ],
                        ),
                        Uniform::new("radius", radius),
                    ],
                )?;
            }
            frame.render_pixel_shader_to(
                &self.program,
                Rectangle::from_size((a.size.w as f64, a.size.h as f64).into()),
                r,
                (a.size.w, a.size.h).into(),
                None,
                opacity,
                &[
                    Uniform::new("color", color),
                    Uniform::new("border", border),
                    Uniform::new("radius", radius),
                ],
            )?;
            Ok(())
        };
        if let Some(outline) = window_outline(s) {
            let (x, y, w, h) = outline.bounds;
            let area = Area::new((x, y).into(), (w, h).into());
            let (color, width) = outline.stroke.unwrap();
            paint(area, color.map(|c| f32::from(c) / 255.), 1., width, outline.radius, false)?;
        }
        for &r in &self.preview.zones {
            paint(r, [0.48, 0.48, 0.48, 0.26], 1., 0., 6., false)?;
        }
        let p = Self::phase(self.selected_at, o.preview_time, s);
        if let Some(r) = self.area(p) {
            paint(
                r,
                [accent[0], accent[1], accent[2], 0.56],
                if self.from.is_some() { 1. } else { p },
                0.,
                8.,
                o.preview_blur,
            )?;
        }
        let p = Self::phase(self.assistant_at, o.snap_time, s);
        for &(id, mut r) in &self.preview.mini {
            r.loc.y -= ((1. - p) * 14.).round() as i32;
            paint(
                r,
                if self.preview.snap_layout == Some(id) {
                    accent
                } else {
                    [0.4, 0.4, 0.4, 0.82]
                },
                p,
                0.,
                4.,
                o.snap_blur,
            )?;
        }
        Ok(())
    }
}
