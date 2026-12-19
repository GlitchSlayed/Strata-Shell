//! Decode image overlays off-thread and upload on the consuming backend.
use gdk_pixbuf::Pixbuf;
use smithay::backend::{
    allocator::Fourcc,
    renderer::{
        ImportMem,
        gles::{GlesError, GlesRenderer, GlesTexture, ffi},
    },
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak, mpsc},
};

#[cfg(feature = "vulkan")]
#[derive(Clone)]
pub(crate) struct Decoded(pub Arc<Pixels>);

#[cfg(feature = "vulkan")]
impl PartialEq for Decoded {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

pub(crate) struct Pixels {
    pub original: [f32; 2],
    pub size: (i32, i32),
    pub bytes: Vec<u8>,
}
fn decode(path: &str) -> Option<Pixels> {
    if !std::path::Path::new(path).is_file() {
        return None;
    }
    let (_, w, h) = Pixbuf::file_info(path)?;
    if w <= 0 || h <= 0 {
        return None;
    }
    let scale = (512. / w.max(h) as f64).min(1.);
    let pix = Pixbuf::from_file_at_scale(
        path,
        (w as f64 * scale).round().max(1.) as i32,
        (h as f64 * scale).round().max(1.) as i32,
        true,
    )
    .ok()?;
    let size = (pix.width(), pix.height());
    Some(Pixels {
        original: [w as f32, h as f32],
        size,
        bytes: premultiplied_rgba(&pix),
    })
}

// GdkPixbuf may pad rows, and the last row need only contain its visible pixels.
fn premultiplied_rgba(pix: &Pixbuf) -> Vec<u8> {
    let width = pix.width() as usize;
    let height = pix.height() as usize;
    let data = pix.read_pixel_bytes();
    let rows = data.chunks(pix.rowstride() as usize).take(height);
    let mut pixels = Vec::with_capacity(width * height);
    if pix.has_alpha() {
        for row in rows {
            let (rgba, _) = row[..width * 4].as_chunks::<4>();
            pixels.extend(rgba.iter().map(|&[r, g, b, a]| {
                let premultiply = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
                [premultiply(r), premultiply(g), premultiply(b), a]
            }));
        }
    } else {
        for row in rows {
            let (rgb, _) = row[..width * 3].as_chunks::<3>();
            pixels.extend(rgb.iter().map(|&[r, g, b]| [r, g, b, 255]));
        }
    }
    pixels.into_flattened()
}
pub struct Overlay {
    pub original: [f32; 2],
    pub texture: GlesTexture,
}
impl Overlay {
    pub fn bind(&self, renderer: &mut GlesRenderer) -> Result<(), GlesError> {
        renderer.with_context(|gl| unsafe {
            // Smithay uses unit zero for the scene sampler.
            gl.ActiveTexture(ffi::TEXTURE1);
            gl.BindTexture(ffi::TEXTURE_2D, self.texture.tex_id());
            gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
            gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
            gl.TexParameteri(
                ffi::TEXTURE_2D,
                ffi::TEXTURE_WRAP_S,
                ffi::CLAMP_TO_EDGE as i32,
            );
            gl.TexParameteri(
                ffi::TEXTURE_2D,
                ffi::TEXTURE_WRAP_T,
                ffi::CLAMP_TO_EDGE as i32,
            );
            gl.ActiveTexture(ffi::TEXTURE0);
        })
    }
}
impl Pixels {
    fn upload(&self, renderer: &mut GlesRenderer) -> Result<Overlay, GlesError> {
        let texture =
            renderer.import_memory(&self.bytes, Fourcc::Abgr8888, self.size.into(), false)?;
        Ok(Overlay {
            original: self.original,
            texture,
        })
    }
}

enum Transfer {
    Uploaded(Overlay, Pixels),
    Local(Pixels),
}
enum Asset {
    Loading {
        reply: mpsc::Receiver<Option<Transfer>>,
        _interest: Arc<()>,
    },
    Ready {
        overlay: Option<Overlay>,
        #[cfg(feature = "vulkan")]
        pixels: Decoded,
    },
    Failed,
}
struct Request {
    path: String,
    decode_only: bool,
    interest: Weak<()>,
    reply: mpsc::Sender<Option<Transfer>>,
}

struct UploadWorker {
    requests: Option<mpsc::Sender<Request>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for UploadWorker {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn start_worker(
    renderer: &GlesRenderer,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<UploadWorker> {
    let primary = renderer.egl_context();
    let context = smithay::backend::egl::EGLContext::new_shared(primary.display(), primary).ok();
    let (sender, requests) = mpsc::channel::<Request>();
    let thread = std::thread::Builder::new()
        .name("strata-upload".into())
        .spawn(move || {
            // The new context has never been current on another thread.
            let mut gpu = context.and_then(|ctx| crate::presentation::renderer(ctx).ok());
            for request in requests {
                if request.interest.upgrade().is_none() {
                    continue;
                }
                let result = decode(&request.path).and_then(|pixels| {
                    request.interest.upgrade()?;
                    Some(transfer(
                        pixels,
                        if request.decode_only {
                            None
                        } else {
                            gpu.as_mut()
                        },
                    ))
                });
                if request.reply.send(result).is_ok() {
                    wake();
                }
            }
        })?;
    Ok(UploadWorker {
        requests: Some(sender),
        thread: Some(thread),
    })
}

fn transfer(pixels: Pixels, gpu: Option<&mut GlesRenderer>) -> Transfer {
    if let Some(renderer) = gpu {
        if let Ok(overlay) = pixels.upload(renderer) {
            // The effect samples a raw texture ID. Publish it only after the upload
            // context completes its writes, so the presentation thread never waits.
            if matches!(
                renderer.with_context(|gl| unsafe {
                    gl.Finish();
                    gl.GetError()
                }),
                Ok(ffi::NO_ERROR)
            ) {
                return Transfer::Uploaded(overlay, pixels);
            }
        }
    }
    Transfer::Local(pixels)
}

struct AssetEntry {
    asset: Asset,
    requested: bool,
}

pub struct Images {
    wake: Arc<dyn Fn() + Send + Sync>,
    assets: HashMap<String, AssetEntry>,
    worker: Option<UploadWorker>,
}
impl Images {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            wake,
            assets: HashMap::new(),
            worker: None,
        }
    }

    /// Preserve textures already displayed so unlock can use them on its first frame.
    pub(crate) fn suspend(&mut self) {
        self.assets
            .retain(|_, entry| matches!(entry.asset, Asset::Ready { .. }));
    }

    /// A disconnected output can release every texture without joining a busy decoder.
    pub(crate) fn clear(&mut self) {
        self.assets = HashMap::new();
    }

    pub fn loading(&self) -> bool {
        self.assets
            .values()
            .any(|entry| matches!(entry.asset, Asset::Loading { .. }))
    }

    fn request(&mut self, renderer: &GlesRenderer, path: &str, decode_only: bool) -> Asset {
        if self.worker.is_none() {
            match start_worker(renderer, self.wake.clone()) {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    eprintln!("Strata could not start the image worker: {error}");
                    return Asset::Failed;
                }
            }
        }
        let (tx, rx) = mpsc::channel();
        let interest = Arc::new(());
        let request = Request {
            path: path.to_owned(),
            decode_only,
            interest: Arc::downgrade(&interest),
            reply: tx,
        };
        let worker = self.worker.as_ref().unwrap();
        if worker.requests.as_ref().unwrap().send(request).is_err() {
            self.worker = None;
            return Asset::Failed;
        }
        Asset::Loading {
            reply: rx,
            _interest: interest,
        }
    }

    pub fn update<'a>(
        &mut self,
        renderer: &mut GlesRenderer,
        paths: impl Iterator<Item = &'a str>,
    ) -> HashSet<String> {
        self.update_assets(renderer, paths, false)
    }

    #[cfg(feature = "vulkan")]
    pub fn resolve_filters(
        &mut self,
        renderer: &mut GlesRenderer,
        filters: &mut [Option<crate::client_scene::PanelBlur>],
    ) {
        use crate::effects::PanelEffect;
        let paths = filters.iter().flatten().flat_map(|p| &p.effects).filter_map(|stage| match stage {
            PanelEffect::Image { config, .. } => Some(config.image_path.as_str()),
            _ => None,
        });
        self.update_assets(renderer, paths, true);
        for stage in filters.iter_mut().flatten().flat_map(|p| &mut p.effects) {
            if let PanelEffect::Image {
                config, decoded, ..
            } = stage
            {
                *decoded = match self
                    .assets
                    .get(&config.image_path)
                    .map(|entry| &entry.asset)
                {
                    Some(Asset::Ready { pixels, .. }) => Some(pixels.clone()),
                    _ => None,
                };
            }
        }
    }

    fn update_assets<'a>(
        &mut self,
        renderer: &mut GlesRenderer,
        paths: impl Iterator<Item = &'a str>,
        decode_only: bool,
    ) -> HashSet<String> {
        for path in paths {
            if let Some(entry) = self.assets.get_mut(path) {
                entry.requested = true;
            } else {
                let asset = self.request(renderer, path, decode_only);
                self.assets.insert(
                    path.to_owned(),
                    AssetEntry {
                        asset,
                        requested: true,
                    },
                );
            }
        }

        let mut changed = HashSet::new();
        self.assets.retain(|path, entry| {
            // A path shared by several surfaces has one transfer and one completion.
            // Dropping an unrequested entry also cancels interest in its pending load.
            if !std::mem::take(&mut entry.requested) {
                return false;
            }
            if let Asset::Loading { reply, .. } = &entry.asset {
                let (overlay, pixels) = match reply.try_recv() {
                    Ok(Some(Transfer::Uploaded(overlay, pixels))) => (Some(overlay), pixels),
                    Ok(Some(Transfer::Local(pixels))) => (None, pixels),
                    Err(mpsc::TryRecvError::Empty) => return true,
                    _ => {
                        eprintln!("Strata could not load blur image {path:?}");
                        entry.asset = Asset::Failed;
                        return true;
                    }
                };
                let overlay = if decode_only {
                    overlay
                } else {
                    overlay.or_else(|| pixels.upload(renderer).ok())
                };
                if !decode_only && overlay.is_none() {
                    entry.asset = Asset::Failed;
                    return true;
                }
                entry.asset = Asset::Ready {
                    overlay,
                    #[cfg(feature = "vulkan")]
                    pixels: Decoded(Arc::new(pixels)),
                };
                changed.insert(path.clone());
            }
            #[cfg(feature = "vulkan")]
            if !decode_only
                && let Asset::Ready { overlay, pixels } = &mut entry.asset
                && overlay.is_none()
            {
                // A temporary GLES route can consume an already decoded Vulkan asset.
                *overlay = pixels.0.upload(renderer).ok();
                if overlay.is_some() {
                    changed.insert(path.clone());
                } else {
                    entry.asset = Asset::Failed;
                }
            }
            true
        });
        changed
    }
    pub fn get(&self, path: &str) -> Option<&Overlay> {
        match &self.assets.get(path)?.asset {
            Asset::Ready { overlay, .. } => overlay.as_ref(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode_preserves_tile_dimensions_and_uploads_bounded_premultiplied_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("overlay.png");
        image::RgbaImage::from_pixel(1024, 512, image::Rgba([240, 120, 60, 85]))
            .save(&file)
            .unwrap();
        let decoded = decode(file.to_str().unwrap()).unwrap();
        assert_eq!(decoded.original, [1024., 512.]);
        assert_eq!(decoded.size, (512, 256));
        assert_eq!(decoded.bytes.len(), 512 * 256 * 4);
        assert_eq!(&decoded.bytes[..4], &[80, 40, 20, 85]);
    }
    #[test]
    fn premultiplication_ignores_padding_and_rounds_every_alpha_and_channel_value() {
        const WIDTH: usize = 256;
        const STRIDE: usize = WIDTH * 4 + 8;
        let mut bytes = vec![0xcd; STRIDE * 255 + WIDTH * 4];
        let mut expected = Vec::with_capacity(WIDTH * 256 * 4);
        for alpha in 0..=255u8 {
            for channel in 0..=255u8 {
                let rgb = [channel, 255 - channel, channel.rotate_left(3)];
                let offset = usize::from(alpha) * STRIDE + usize::from(channel) * 4;
                bytes[offset..offset + 3].copy_from_slice(&rgb);
                bytes[offset + 3] = alpha;
                expected.extend(rgb.map(|c| ((u32::from(c) * u32::from(alpha) + 127) / 255) as u8));
                expected.push(alpha);
            }
        }
        // Cover a tightly bounded last row and backing storage with unused bytes after it.
        for extra in [0, STRIDE] {
            let mut storage = bytes.clone();
            storage.resize(bytes.len() + extra, 0xcd);
            let pix = Pixbuf::from_bytes(
                &gio::glib::Bytes::from_owned(storage),
                gdk_pixbuf::Colorspace::Rgb,
                true,
                8,
                WIDTH as i32,
                256,
                STRIDE as i32,
            );
            assert_eq!(premultiplied_rgba(&pix), expected);
        }
    }

    #[test]
    fn decode_respects_rgb_row_padding() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rgb.png");
        let pixels = image::RgbImage::from_fn(3, 2, |x, y| image::Rgb([x as u8, y as u8, 42]));
        pixels.save(&file).unwrap();
        let decoded = decode(file.to_str().unwrap()).unwrap();
        let expected: Vec<_> = pixels
            .pixels()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
        assert_eq!(decoded.bytes, expected);
    }
    fn test_renderer() -> GlesRenderer {
        use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
        EGLDevice::enumerate()
            .unwrap()
            .find_map(|device| {
                let display = unsafe { EGLDisplay::new(device) }.ok()?;
                let context = EGLContext::new(&display).ok()?;
                unsafe { GlesRenderer::new(context) }.ok()
            })
            .expect("GLES device")
    }

    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn shared_paths_remain_until_the_last_consumer_leaves() {
        let mut renderer = test_renderer();
        let mut images = Images::new(Arc::new(|| {}));
        let (tx, requests) = mpsc::channel();
        images.worker = Some(UploadWorker {
            requests: Some(tx),
            thread: None,
        });
        let shared = "shared.png";
        let second = "second.png";
        assert!(
            images
                .update(&mut renderer, [shared, second, shared].into_iter())
                .is_empty()
        );
        let first = requests.try_recv().unwrap();
        let other = requests.try_recv().unwrap();
        assert_eq!((&*first.path, &*other.path), (shared, second));
        assert!(requests.try_recv().is_err());

        // Only one surface continues to request the first image.
        assert!(
            images
                .update(&mut renderer, [shared].into_iter())
                .is_empty()
        );
        assert!(other.interest.upgrade().is_none());
        assert!(other.reply.send(None).is_err());
        let pixels = Pixels {
            original: [1., 1.],
            size: (1, 1),
            bytes: vec![1, 2, 3, 255],
        };
        assert!(first.reply.send(Some(Transfer::Local(pixels))).is_ok());
        assert_eq!(
            images.update(&mut renderer, [shared, shared].into_iter()),
            HashSet::from([shared.to_owned()])
        );
        assert!(images.get(shared).is_some());
        assert!(
            images
                .update(&mut renderer, [shared].into_iter())
                .is_empty()
        );
        assert!(requests.try_recv().is_err());

        images.update(&mut renderer, std::iter::empty());
        assert!(images.get(shared).is_none());
        images.update(&mut renderer, [second].into_iter());
        assert!(requests.try_recv().unwrap().reply.send(None).is_ok());
        assert!(
            images
                .update(&mut renderer, [second].into_iter())
                .is_empty()
        );
        assert!(!images.loading() && images.get(second).is_none());
        assert!(requests.try_recv().is_err());
        images.update(&mut renderer, std::iter::empty());
        images.update(&mut renderer, [second].into_iter());
        assert_eq!(requests.try_recv().unwrap().path, second);
    }

    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn suspending_cancels_pending_transfers_but_keeps_displayed_textures_until_disconnect() {
        let mut renderer = test_renderer();
        let mut images = Images::new(Arc::new(|| {}));
        let (tx, requests) = mpsc::channel();
        images.worker = Some(UploadWorker {
            requests: Some(tx),
            thread: None,
        });
        images.update(&mut renderer, ["shown"].into_iter());
        let pixels = Pixels {
            original: [1., 1.],
            size: (1, 1),
            bytes: vec![4, 5, 6, 255],
        };
        assert!(
            requests
                .try_recv()
                .unwrap()
                .reply
                .send(Some(Transfer::Local(pixels)))
                .is_ok()
        );
        images.update(&mut renderer, ["shown", "pending"].into_iter());
        let pending = requests.try_recv().unwrap();
        images.suspend();
        assert!(images.get("shown").is_some() && !images.loading());
        assert!(pending.interest.upgrade().is_none() && pending.reply.send(None).is_err());
        images.update(&mut renderer, ["shown", "pending"].into_iter());
        assert_eq!(requests.try_recv().unwrap().path, "pending");
        assert!(requests.try_recv().is_err());
        images.clear();
        assert!(images.get("shown").is_none() && !images.loading());
    }

    #[test]
    #[ignore = "requires a shareable EGL device with a GLES renderer"]
    fn shared_upload_wakes_consumer_and_matches_local_fallback() {
        let mut renderer = test_renderer();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("overlay.png");
        image::RgbaImage::from_fn(3, 2, |x, y| {
            image::Rgba([x as u8 * 100, y as u8 * 200, 61, 85])
        })
        .save(&file)
        .unwrap();
        let path = file.to_str().unwrap();
        let pixels = decode(path).unwrap();
        let expected = pixels.bytes.clone();
        let Transfer::Local(local) = transfer(pixels, None) else {
            panic!("local fallback")
        };
        let local = local.upload(&mut renderer).unwrap();
        let (wake, awake) = mpsc::channel();
        let worker = start_worker(
            &renderer,
            Arc::new(move || {
                let _ = wake.send(());
            }),
        )
        .unwrap();
        let interest = Arc::new(());
        let (reply, result) = mpsc::channel();
        worker
            .requests
            .as_ref()
            .unwrap()
            .send(Request {
                path: path.into(),
                decode_only: false,
                interest: Arc::downgrade(&interest),
                reply,
            })
            .unwrap();
        awake
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let Some(Transfer::Uploaded(shared, _)) = result.try_recv().unwrap() else {
            panic!("expected shared GPU upload")
        };
        for overlay in [shared, local] {
            let actual = renderer
                .with_context(|gl| unsafe {
                    let mut id = 0;
                    gl.GenFramebuffers(1, &mut id);
                    gl.BindFramebuffer(ffi::FRAMEBUFFER, id);
                    gl.FramebufferTexture2D(
                        ffi::FRAMEBUFFER,
                        ffi::COLOR_ATTACHMENT0,
                        ffi::TEXTURE_2D,
                        overlay.texture.tex_id(),
                        0,
                    );
                    assert_eq!(
                        gl.CheckFramebufferStatus(ffi::FRAMEBUFFER),
                        ffi::FRAMEBUFFER_COMPLETE
                    );
                    let mut bytes = vec![0u8; 24];
                    gl.ReadPixels(
                        0,
                        0,
                        3,
                        2,
                        ffi::RGBA,
                        ffi::UNSIGNED_BYTE,
                        bytes.as_mut_ptr().cast(),
                    );
                    gl.DeleteFramebuffers(1, &id);
                    bytes
                })
                .unwrap();
            assert_eq!(actual, expected);
        }
    }
}
