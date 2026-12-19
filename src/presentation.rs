//! Presentation choices shared by the shell event loop and its render worker.
mod program_cache;
mod selection;
pub(crate) use selection::Selection;
use crate::{kms::native, output_color::OutputColor};
use smithay::{
    backend::{
        egl::{EGLError, Error as EglError, context::GlAttributes},
        renderer::gles::{GlesRenderer, GlesTarget},
        winit::{Error as WinitError, WinitGraphicsBackend, WinitHost},
    },
    reexports::calloop::ping::Ping,
    utils::{Physical, Rectangle, Size},
};
use std::sync::Arc;
type Error = Box<dyn std::error::Error>;

/// The calling backend transfers a fresh EGL context to its owning worker.
pub(crate) fn renderer(context: smithay::backend::egl::EGLContext) -> Result<GlesRenderer, smithay::backend::renderer::gles::GlesError> {
    unsafe { GlesRenderer::with_program_binary_cache(context, program_cache::open) }
}

/// Logs the selected device and enforces the explicit opt-in for software rendering.
pub(crate) fn check_renderer(gpu: &mut GlesRenderer) -> Result<bool, Error> {
    let renderer_name = gpu.with_context(|gl| unsafe {
        let name = gl.GetString(0x1F01); // GL_RENDERER, valid while the context is current.
        if name.is_null() {
            "unknown".to_string()
        } else {
            std::ffi::CStr::from_ptr(name.cast())
                .to_string_lossy()
                .into_owned()
        }
    })?;
    eprintln!("GLES renderer: {renderer_name}");
    let lower = renderer_name.to_lowercase();
    let software = ["llvmpipe", "softpipe", "swrast", "software rasterizer"]
        .iter()
        .any(|name| lower.contains(name));
    if software && !std::env::args().any(|arg| arg == "--allow-software-rendering") {
        return Err("A software GLES renderer was selected. Install your GPU's EGL driver, or use --allow-software-rendering for testing.".into());
    }

    Ok(software)
}

#[derive(Clone)]
pub(crate) enum Host {
    Nested(WinitHost),
    Kms(Arc<native::Connector>, Ping),
}
impl Host {
    pub(crate) fn redraw(&self) {
        match self {
            Self::Nested(h) => h.window().request_redraw(),
            Self::Kms(_, p) => p.ping(),
        }
    }
    pub(crate) fn size(&self) -> Size<i32, Physical> {
        match self {
            Self::Nested(h) => <(i32, i32)>::from(h.window().surface_size()).into(),
            Self::Kms(o, _) => o.current_mode().size,
        }
    }
    pub(crate) fn refresh(&self) -> Option<i32> {
        match self {
            Self::Nested(h) => h
                .window()
                .current_monitor()?
                .current_video_mode()?
                .refresh_rate_millihertz()
                .and_then(|r| i32::try_from(r.get()).ok()),
            Self::Kms(o, _) => Some(o.current_mode().refresh),
        }
    }
    pub(crate) fn scale(&self, config: &strata_shell::config::Config) -> f64 {
        use strata_shell::native_display::scale::factor;
        match self {
            Self::Nested(h) => crate::output_scale::resolve(config.output_scale, h.window().scale_factor()),
            Self::Kms(output, _) => match config.native_scales.get(&output.group_key) {
                Some(&units) => factor(units),
                None => crate::output_scale::resolve(config.output_scale, factor(output.recommended_scale())),
            },
        }
    }
    pub(crate) fn graphics(self) -> Result<Graphics, Error> {
        Ok(match self {
            Self::Nested(host) => {
                #[cfg(feature = "vulkan")]
                {
                    let choice = Selection::current()?;
                    if matches!(choice, Selection::Blit | Selection::Sampled) {
                        return Ok(Graphics::Vulkan(Box::new(crate::vulkan::Presentation::new(
                            host, choice == Selection::Sampled,
                        )?)));
                    }
                }
                let create = |version| {
                    host.graphics_with_renderer::<GlesRenderer>(GlAttributes {
                        version,
                        profile: None,
                        debug: cfg!(debug_assertions),
                        vsync: false,
                    }, renderer)
                };
                let graphics = match create((3, 0)) {
                    Err(WinitError::Egl(EglError::NoAvailablePixelFormat
                        | EglError::OpenGlVersionNotSupported(_)
                        | EglError::CreationFailed(EGLError::BadMatch | EGLError::BadConfig | EGLError::BadAttribute))) => {
                        eprintln!("Nested EGL host has no compatible GLES 3 configuration, trying GLES 2");
                        create((2, 0))?
                    }
                    result => result?,
                };
                Graphics::Nested(graphics)
            }
            Self::Kms(output, _) => Graphics::Kms(Box::new(native::Graphics::new(output)?)),
        })
    }
}

pub(crate) enum Graphics {
    #[cfg(feature = "vulkan")]
    Vulkan(Box<crate::vulkan::Presentation>),
    Nested(WinitGraphicsBackend<GlesRenderer>),
    Kms(Box<native::Graphics>),
}
#[cfg(feature = "vulkan")]
pub(crate) struct PresentedClient {
    pub pixels: [i64; 2],
    pub upload: crate::shell_ui::raster_texture::Upload,
    pub flip_wait: std::time::Duration,
}

impl Graphics {
    #[cfg(feature = "vulkan")]
    pub(crate) fn preferred_imports(
        &mut self,
        device: libc::dev_t,
    ) -> smithay::backend::allocator::format::FormatSet {
        match self {
            Self::Vulkan(presenter) => presenter.preferred_imports(device),
            Self::Kms(native) => native.preferred_imports(device),
            Self::Nested(_) => Default::default(),
        }
    }
    #[cfg(feature = "vulkan")]
    pub(crate) fn present_client(
        &mut self,
        scene: &crate::client_scene::SampledScene,
        indicator: Option<crate::output_damage::Region>,
        size: Size<i32, Physical>,
        color: OutputColor,
    ) -> Result<Option<PresentedClient>, Error> {
        if scene.output_size != size {
            return Ok(None);
        }
        match self {
            Self::Vulkan(presenter) => {
                if !presenter.present_client(scene, indicator, size, color.active().then_some(color))? {
                    return Ok(None);
                }
                Ok(Some(PresentedClient {
                    pixels: presenter.client_pixels(),
                    upload: presenter.client_upload(),
                    flip_wait: std::time::Duration::ZERO,
                }))
            }
            Self::Kms(native) => native.present_client(scene, indicator, color.active().then_some(color)),
            Self::Nested(_) => Ok(None),
        }
    }
    pub(crate) fn client_active(&self) -> bool {
        match self {
            #[cfg(feature = "vulkan")]
            Self::Vulkan(presenter) => presenter.client_active(),
            Self::Kms(native) => native.client_active(),
            Self::Nested(_) => false,
        }
    }
    pub(crate) fn submitted_clock(&self) -> crate::output_timing::CallbackClock {
        use crate::output_timing::CallbackClock;
        match self {
            #[cfg(feature = "vulkan")]
            Self::Vulkan(_) => CallbackClock::Timer,
            Self::Nested(_) => CallbackClock::Timer,
            Self::Kms(_) => CallbackClock::PageFlip,
        }
    }
    /// True only for a composition target that still holds the preceding
    /// output. The Vulkan swapchain has its own independent image ages.
    pub(crate) fn retains_composition(&self, _size: Size<i32, Physical>) -> bool {
        match self {
            #[cfg(feature = "vulkan")]
            Self::Vulkan(presenter) => presenter.retains_composition(_size),
            Self::Nested(_) => false,
            Self::Kms(_) => true,
        }
    }
    pub(crate) fn renderer(&mut self) -> &mut GlesRenderer {
        match self {
            #[cfg(feature = "vulkan")]
            Self::Vulkan(b) => &mut b.renderer,
            Self::Nested(b) => b.renderer(),
            Self::Kms(b) => &mut b.renderer,
        }
    }
    pub(crate) fn window_size(&self) -> Size<i32, Physical> {
        match self {
            #[cfg(feature = "vulkan")]
            Self::Vulkan(b) => b.size(),
            Self::Nested(b) => b.window_size(),
            Self::Kms(b) => b.size(),
        }
    }
    pub(crate) fn bind(&mut self, _size: Size<i32, Physical>) -> Result<(&mut GlesRenderer, GlesTarget<'_>), Error> {
        match self {
            #[cfg(feature = "vulkan")]
            Self::Vulkan(b) => b.bind(_size),
            Self::Nested(b) => Ok(b.bind()?),
            Self::Kms(b) => b.bind(),
        }
    }
    /// Allocate and validate the complete batch before suppressing any GLES
    /// pixels. A deliberately unsupported layout follows the existing route.
    pub(crate) fn stage_indicator(
        &mut self,
        _size: Size<i32, Physical>,
        _scale: f64,
        _display: &crate::osd::Display,
        _alpha: u8,
    ) -> Result<bool, Error> {
        #[cfg(feature = "vulkan")]
        if matches!(self, Self::Vulkan(_) | Self::Kms(_))
            && let Some(page) = crate::shell_ui::sprites::Page::raster(
                &_display.buffer, _display.bounds(_size, _scale))
        {
            return self.stage_sprites(_size, std::iter::once(&page), _alpha);
        }
        Ok(false)
    }

    #[cfg(feature = "vulkan")]
    pub(crate) fn stage_panel(
        &mut self,
        size: Size<i32, Physical>,
        buffer: &smithay::backend::renderer::element::memory::MemoryRenderBuffer,
        bounds: crate::output_damage::Region,
        scale: f64,
        indicator: Option<(&crate::osd::Display, u8)>,
    ) -> Result<bool, Error> {
        let Some(page) = crate::shell_ui::sprites::Page::raster(buffer, bounds) else {
            return Ok(false);
        };
        self.stage_with_indicator(size, std::iter::once(std::slice::from_ref(&page)), scale, indicator)
    }

    /// One submission owns both layers. Never replace an already staged
    /// switcher with a second batch for the fading indicator.
    pub(crate) fn stage_switcher(
        &mut self,
        size: Size<i32, Physical>,
        art: &[std::sync::Arc<[crate::shell_ui::sprites::Page]>],
        _scale: f64,
        _indicator: Option<(&crate::osd::Display, u8)>,
    ) -> Result<bool, Error> {
        self.stage_with_indicator(size, art.iter().map(|group| group.as_ref()), _scale, _indicator)
    }

    fn stage_with_indicator<'a>(
        &mut self,
        size: Size<i32, Physical>,
        groups: impl Iterator<Item = &'a [crate::shell_ui::sprites::Page]> + Clone,
        _scale: f64,
        _indicator: Option<(&crate::osd::Display, u8)>,
    ) -> Result<bool, Error> {
        #[cfg(feature = "vulkan")]
        if let Some((display, alpha)) = _indicator {
            let Some(mut page) = crate::shell_ui::sprites::Page::raster(
                &display.buffer, display.bounds(size, _scale))
            else { return Ok(false) };
            page.opacity = alpha;
            return self.stage_sprites(size, groups.flat_map(|group| group.iter()).chain(std::iter::once(&page)), 255);
        }
        self.stage_sprites(size, groups.flatten(), 255)
    }

    pub(crate) fn stage_sprites<'a>(
        &mut self,
        _size: Size<i32, Physical>,
        _pages: impl Iterator<Item = &'a crate::shell_ui::sprites::Page> + Clone,
        _alpha: u8,
    ) -> Result<bool, Error> {
        #[cfg(feature = "vulkan")]
        {
            let staged = match self {
                Self::Vulkan(presenter) => presenter.stage_sprites(_size, _pages, _alpha),
                Self::Kms(native) => native.stage_sprites(_size, _pages, _alpha),
                Self::Nested(_) => return Ok(false),
            };
            return match staged {
                Ok(ready) => Ok(ready),
                Err(error) if error.downcast_ref::<smithay::reexports::ash::vk::Result>()
                    == Some(&smithay::reexports::ash::vk::Result::ERROR_DEVICE_LOST) => Err(error),
                Err(error) => {
                    eprintln!("Vulkan foreground batch unavailable, using GLES: {error}");
                    Ok(false)
                }
            };
        }
        #[cfg(not(feature = "vulkan"))]
        Ok(false)
    }

    pub(crate) fn display_adjustment(&self, _color: OutputColor) -> Option<OutputColor> {
        #[cfg(feature = "vulkan")]
        if _color.active() && match self {
            Self::Vulkan(presenter) => presenter.sampled(),
            Self::Kms(native) => native.vulkan_stage(),
            Self::Nested(_) => false,
        } {
            return Some(_color);
        }
        None
    }

    pub(crate) fn submit_sprites(&mut self, _dirty: &[Rectangle<i32, Physical>], _defer: bool, _color: Option<OutputColor>) -> Result<std::time::Duration, Error> {
        #[cfg(feature = "vulkan")]
        match self {
            Self::Vulkan(presenter) => {
                presenter.submit_sprites(_dirty, _color)?;
                return Ok(std::time::Duration::ZERO);
            }
            Self::Kms(native) => return native.submit_stage(_dirty, _defer, _color, true),
            Self::Nested(_) => {}
        }
        Err("foreground requires a sampled Vulkan presenter".into())
    }

    pub(crate) fn submit_lock(&mut self, dirty: &[Rectangle<i32, Physical>], _color: Option<OutputColor>) -> Result<std::time::Duration, Error> {
        #[cfg(feature = "vulkan")]
        if let Self::Vulkan(presenter) = self {
            let start = std::time::Instant::now();
            presenter.submit_lock(dirty, _color)?;
            return Ok(start.elapsed());
        }
        self.submit(dirty, false, _color)
    }
    pub(crate) fn submit(&mut self, dirty: &[Rectangle<i32, Physical>], defer: bool, _color: Option<OutputColor>) -> Result<std::time::Duration, Error> {
        match self {
            #[cfg(feature = "vulkan")]
            Self::Vulkan(b) => {
                b.submit(dirty, _color)?;
                Ok(std::time::Duration::ZERO)
            }
            Self::Nested(b) => {
                b.submit(Some(dirty))?;
                Ok(std::time::Duration::ZERO)
            }
            Self::Kms(b) => b.submit(dirty, defer, _color),
        }
    }
}

#[cfg(test)]
pub(crate) fn test_gpu(allow_instancing: bool) -> smithay::backend::renderer::gles::GlesRenderer {
    use smithay::backend::{
        egl::{EGLContext, EGLDevice, EGLDisplay},
        renderer::gles::{Capability, GlesRenderer},
    };
    EGLDevice::enumerate()
        .unwrap()
        .find_map(|device| {
            let display = unsafe { EGLDisplay::new(device) }.ok()?;
            let context = EGLContext::new(&display).ok()?;
            let mut capabilities =
                unsafe { GlesRenderer::supported_capabilities(&context) }.ok()?;
            if !allow_instancing {
                capabilities.retain(|c| *c != Capability::Instancing);
            }
            unsafe { GlesRenderer::with_capabilities(context, capabilities) }.ok()
        })
        .expect("GLES device")
}
