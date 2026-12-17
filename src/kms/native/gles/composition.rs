//! Pair one retained compositor stage with its validated output slots.
//! Never mix implicitly laid-out dumb buffers with Vulkan imports.
use super::{
    Connector, Error, GlesRenderer, GlesTarget, GlesTexture, OUTPUT_FORMAT, Region, Slot, Transfer,
    TransferPolicy,
};
use smithay::{
    backend::renderer::{Bind, Frame, Offscreen, Renderer},
    reexports::drm::control::Device,
    utils::Transform,
};

pub(super) enum Composition {
    Gles {
        stage: GlesTexture,
        transfer: Transfer,
    },
    #[cfg(feature = "vulkan")]
    Vulkan(Box<crate::vulkan::NativeOutput>),
}

impl Composition {
    pub(super) fn prepare(
        output: &Connector,
        renderer: &mut GlesRenderer,
        policy: TransferPolicy,
        size: (i32, i32),
        mode: Option<usize>,
    ) -> Result<(Self, [Slot; 2]), Error> {
        #[cfg(feature = "vulkan")]
        if crate::presentation::Selection::current()? == crate::presentation::Selection::Native {
            let mut prepare = || -> Result<_, Error> {
                if policy != TransferPolicy::PreferDmabuf {
                    return Err("Vulkan KMS requires a hardware EGL stage".into());
                }
                let target = crate::vulkan::NativeOutput::new(&output.path, renderer, size.into())?;
                let [a, b] = target.layouts()?;
                let slots = [
                    Slot::import(output, &a, mode)?,
                    Slot::import(output, &b, mode)?,
                ];
                Ok((Self::Vulkan(Box::new(target)), slots))
            };
            match prepare() {
                Ok(pair) => return Ok(pair),
                Err(error) => eprintln!(
                    "KMS Vulkan unavailable on {} ({error}); using GLES",
                    output.name
                ),
            }
        }
        let mut slots = if mode.is_some() {
            let pixels = (size.0 as u32, size.1 as u32);
            [
                Slot::allocate(output, pixels)?,
                Slot::allocate(output, pixels)?,
            ]
        } else {
            [Slot::new(output)?, Slot::new(output)?]
        };
        let stage = renderer.create_buffer(OUTPUT_FORMAT, size.into())?;
        let mut transfer = policy.prepare(renderer, &stage, &mut slots)?;
        // Start a changed mode with a black primary, including a locked preview.
        if mode.is_some() {
            match &mut transfer {
                Transfer::Readback(_) => {
                    let storage = slots[0].storage.as_mut().ok_or("missing dumb buffer")?;
                    output.card.map_dumb_buffer(storage)?.fill(0);
                }
                Transfer::Gpu(buffers) => {
                    let mut fb = renderer.bind(&mut buffers[0])?;
                    let mut pass = renderer.render(&mut fb, size.into(), Transform::Normal)?;
                    pass.clear([0., 0., 0., 1.].into(), &[Region::from_size(size.into())])?;
                    pass.finish()?.wait()?;
                }
            }
        }
        Ok((Self::Gles { stage, transfer }, slots))
    }

    pub(super) fn bind<'a>(
        &'a mut self,
        renderer: &mut GlesRenderer,
    ) -> Result<GlesTarget<'a>, Error> {
        match self {
            Self::Gles { stage, .. } => Ok(renderer.bind(stage)?),
            #[cfg(feature = "vulkan")]
            Self::Vulkan(output) => output.bind(renderer),
        }
    }

    pub(super) fn route(&self) -> &'static str {
        match self {
            Self::Gles {
                transfer: Transfer::Gpu(_),
                ..
            } => "dmabuf",
            Self::Gles {
                transfer: Transfer::Readback(_),
                ..
            } => "readback",
            #[cfg(feature = "vulkan")]
            Self::Vulkan(_) => "vulkan-dmabuf",
        }
    }

    pub(super) fn log(&self, software: bool) {
        match self {
            Self::Gles {
                transfer: Transfer::Gpu(_),
                ..
            } => eprintln!("KMS presentation: GLES to scanout DMA-BUF"),
            Self::Gles {
                transfer: Transfer::Readback(_),
                ..
            } if software => eprintln!("KMS presentation: software GLES readback"),
            Self::Gles {
                transfer: Transfer::Readback(_),
                ..
            } => eprintln!("KMS presentation: GLES readback"),
            #[cfg(feature = "vulkan")]
            Self::Vulkan(output) => eprintln!(
                "KMS presentation: GLES stage to Vulkan DMA-BUF on {}",
                output.name()
            ),
        }
    }
}
