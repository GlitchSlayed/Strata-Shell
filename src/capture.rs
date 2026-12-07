//! User-triggered screenshot and screencast capture of the nested Strata output.
use crate::Smallvil;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Frame, Offscreen, Renderer,
            element::{AsRenderElements, surface::WaylandSurfaceRenderElement},
            gles::{GlesRenderer, GlesTarget},
            utils::draw_render_elements_in_damage,
        },
    },
    utils::{Rectangle, Transform},
};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Screen,
    Window,
    Area((i32, i32), (i32, i32)),
}
#[derive(Clone, Copy)]
pub struct Selection {
    pub target: Target,
    pub record: bool,
    pub drag: bool,
}
impl Selection {
    pub fn rect(&self) -> Option<(i32, i32, i32, i32)> {
        if let Target::Area(a, b) = self.target {
            Some((
                a.0.min(b.0),
                a.1.min(b.1),
                (a.0 - b.0).abs(),
                (a.1 - b.1).abs(),
            ))
        } else {
            None
        }
    }
    pub fn label(&self) -> String {
        format!(
            "{}   ·   {}   ·   S Screen   W Window   A Area   Enter {}   Esc Cancel",
            if self.record {
                "Screencast"
            } else {
                "Screenshot"
            },
            match self.target {
                Target::Screen => "Screen",
                Target::Window => "Window",
                Target::Area(..) => "Drag to select",
            },
            if self.record { "Record" } else { "Save" }
        )
    }
}
pub struct Screenshot {
    size: (u32, u32),
    png: std::sync::OnceLock<Result<Vec<u8>, String>>,
    pixels: std::sync::Mutex<Option<Vec<u8>>>,
}
impl Screenshot {
    pub fn bytes(&self) -> Result<&[u8], &str> {
        self.png
            .get_or_init(|| {
                use image::ImageEncoder;
                let mut png = Vec::new();
                let pixels = self.pixels.lock().unwrap().take().unwrap();
                image::codecs::png::PngEncoder::new(&mut png)
                    .write_image(
                        &pixels,
                        self.size.0,
                        self.size.1,
                        image::ExtendedColorType::Rgba8,
                    )
                    .map_err(|e| e.to_string())?;
                Ok(png)
            })
            .as_ref()
            .map(Vec::as_slice)
            .map_err(String::as_str)
    }
}
struct Recorder {
    tx: mpsc::SyncSender<Vec<u8>>,
    target: Target,
    window: Option<smithay::desktop::Window>,
    size: (i32, i32),
    next: Instant,
}
#[derive(Default)]
pub struct Capture {
    generation: u64,
    pub pending: Option<Request>,
    recorder: Option<Recorder>,
}
fn destination(video: bool) -> std::io::Result<std::path::PathBuf> {
    use gio::glib::{self, UserDirectory};
    let (dir, base, folder, ext) = if video {
        (UserDirectory::Videos, "Videos", "Screencasts", "webm")
    } else {
        (UserDirectory::Pictures, "Pictures", "Screenshots", "png")
    };
    let path = glib::user_special_dir(dir)
        .unwrap_or_else(|| glib::home_dir().join(base))
        .join(folder);
    std::fs::create_dir_all(&path)?;
    Ok(path.join(format!(
        "{} From {}.{}",
        if video { "Screencast" } else { "Screenshot" },
        chrono::Local::now().format("%Y-%m-%d %H-%M-%S-%f"),
        ext
    )))
}
impl Capture {
    pub(crate) fn recording_deadline(&self) -> Option<Instant> {
        self.recorder.as_ref().map(|r| r.next)
    }

    pub fn recording(&self) -> bool {
        self.recorder.is_some()
    }
    pub fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.recorder.take();
    }
    pub fn due(&self) -> bool {
        self.pending.is_some()
            || self
                .recorder
                .as_ref()
                .is_some_and(|r| Instant::now() >= r.next)
    }
}
impl Smallvil {
    pub fn open_capture(&mut self, record: bool) {
        if record && self.capture.recording() {
            self.capture.stop();
            self.shell.recording = false;
            self.shell.invalidate_overlay();
            return;
        }
        self.shell.capture_ui = Some(Selection {
            target: Target::Screen,
            record,
            drag: false,
        });
        self.shell.invalidate_overlay();
    }
    pub fn confirm_capture(&mut self) {
        let Some(ui) = self.shell.capture_ui else {
            return;
        };
        if ui.rect().is_some_and(|(_, _, w, h)| w < 2 || h < 2) {
            return;
        }
        self.shell.capture_ui = None;
        self.queue_capture(ui.target, ui.record, None);
        self.shell.invalidate_overlay();
    }
    pub fn queue_capture(&mut self, target: Target, video: bool, window: Option<smithay::desktop::Window>) {
        let window = if target == Target::Window {
            window.or_else(|| self.active_window().cloned())
        } else {
            None
        };
        self.capture.pending = Some(Request { generation: self.capture.generation, target, video, window });
    }

    pub fn capture_request(&mut self) -> Result<Option<Request>, Box<dyn std::error::Error>> {
        use smithay::utils::IsAlive;
        let request = self.capture.pending.take().or_else(|| {
            self.capture.recorder.as_ref().map(|r| Request {
                generation: self.capture.generation,
                target: r.target,
                video: true,
                window: r.window.clone(),
            })
        });
        if let Some(r) = &request
            && r.target == Target::Window
            && !r.window.as_ref().is_some_and(|w| w.alive())
        {
            return Err("Capture window is closed".into());
        }
        Ok(request)
    }
}
pub struct Request {
    generation: u64,
    target: Target,
    video: bool,
    window: Option<smithay::desktop::Window>,
}
pub struct Captured {
    request: Request,
    dim: (i32, i32),
    pixels: Vec<u8>,
}
impl Request {
    pub fn read(
        self,
        gpu: &mut GlesRenderer,
        fb: &GlesTarget<'_>,
        size: (i32, i32),
        scale:f64,
    ) -> Result<Captured, Box<dyn std::error::Error>> {
        let target = self.target;
        let video = self.video;
        let capture_window = &self.window;
        let full = Rectangle::<i32, smithay::utils::Physical>::from_size(size.into());
        let (map, dim) = if let Some(window) = capture_window.as_ref() {
            let geom = window.geometry();
            let dim = (crate::output_scale::px(geom.size.w,scale), crate::output_scale::px(geom.size.h,scale));
            if dim.0 < 1 || dim.1 < 1 {
                return Err("Window has no content".into());
            }
            let mut texture = gpu.create_buffer(Fourcc::Abgr8888, dim.into())?;
            let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                window.render_elements(gpu, (smithay::utils::Point::from((0,0))-geom.loc).to_physical_precise_round(scale), scale.into(), 1.);
            let rect = Rectangle::from_size(dim.into());
            let mut buffer = gpu.bind(&mut texture)?;
            let mut frame = gpu.render(&mut buffer, rect.size, Transform::Normal)?;
            frame.clear([0., 0., 0., 0.].into(), &[rect])?;
            draw_render_elements_in_damage::<GlesRenderer, _, _>(&mut frame, scale, &elements, &[rect])?;
            drop(frame.finish()?);
            drop(buffer);
            (
                gpu.copy_texture(&texture, Rectangle::from_size(dim.into()), Fourcc::Abgr8888)?,
                dim,
            )
        } else {
            let rect = if let Target::Area(a, b) = target {
                let (x,y,w,h)=crate::output_scale::rect((a.0.min(b.0),a.1.min(b.1),(a.0-b.0).abs(),(a.1-b.1).abs()),scale);
                Rectangle::new((x,y).into(),(w,h).into())
                .intersection(full)
                .ok_or("Empty selection")?
            } else {
                full
            };
            let dim = (rect.size.w, rect.size.h);
            let region =
                Rectangle::new((rect.loc.x, size.1 - rect.loc.y - dim.1).into(), dim.into());
            (gpu.copy_framebuffer(fb, region, Fourcc::Abgr8888)?, dim)
        };
        let data = gpu.map_texture(&map)?;
        let mut pixels = Vec::with_capacity(data.len());
        if target == Target::Window {
            pixels.extend_from_slice(data);
            if !video {
                for pixel in pixels.chunks_exact_mut(4) {
                    let alpha = pixel[3] as u16;
                    if (1..255).contains(&alpha) {
                        for channel in &mut pixel[..3] {
                            *channel =
                                ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
                        }
                    }
                }
            }
        } else {
            for row in data.chunks_exact(dim.0 as usize * 4).rev() {
                pixels.extend_from_slice(row);
            }
        }
        Ok(Captured {
            request: self,
            dim,
            pixels,
        })
    }
}
impl Smallvil {
    pub fn finish_capture(&mut self, captured: Captured) -> Result<(), Box<dyn std::error::Error>> {
        if captured.request.generation != self.capture.generation {
            return Ok(());
        }
        let Captured {
            request:
                Request {
                    target,
                    video,
                    window: capture_window,
                    ..
                },
            dim,
            pixels,
        } = captured;
        if !video {
            let image = std::sync::Arc::new(Screenshot {
                size: (dim.0 as u32, dim.1 as u32),
                png: Default::default(),
                pixels: std::sync::Mutex::new(Some(pixels)),
            });
            smithay::wayland::selection::data_device::set_data_device_selection(
                &self.display_handle,
                &self.seat,
                vec!["image/png".into()],
                crate::clipboard::Content::Image(image.clone()),
            );
            let path = destination(false)?;
            std::thread::spawn(move || match image.bytes() {
                Ok(bytes) => {
                    if let Err(e) = std::fs::write(path, bytes) {
                        eprintln!("Screenshot: {e}");
                    }
                }
                Err(e) => eprintln!("Screenshot: {e}"),
            });
        } else {
            if self.capture.recorder.is_none() {
                let path = destination(true)?;
                let mut child = Command::new("ffmpeg")
                    .args([
                        "-nostdin",
                        "-loglevel",
                        "error",
                        "-n",
                        "-f",
                        "rawvideo",
                        "-pixel_format",
                        "rgba",
                        "-video_size",
                        &format!("{}x{}", dim.0, dim.1),
                        "-framerate",
                        "15",
                        "-i",
                        "pipe:0",
                        "-an",
                        "-c:v",
                        "libvpx-vp9",
                        "-deadline",
                        "realtime",
                        "-cpu-used",
                        "8",
                        "-threads",
                        "2",
                        "-pix_fmt",
                        "yuv420p",
                    ])
                    .arg(path)
                    .stdin(Stdio::piped())
                    .spawn()?;
                let mut pipe = child.stdin.take().unwrap();
                let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(2);
                std::thread::spawn(move || {
                    if let Ok(mut latest) = rx.recv() {
                        let mut due = Instant::now();
                        let period = Duration::from_secs_f64(1.0 / 15.0);
                        'encode: loop {
                            while let Some(wait) = due.checked_duration_since(Instant::now()) {
                                match rx.recv_timeout(wait) {
                                    Ok(next) => latest = next,
                                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                                    Err(mpsc::RecvTimeoutError::Disconnected) => break 'encode,
                                }
                            }
                            if pipe.write_all(&latest).is_err() {
                                break;
                            }
                            due += period;
                            // Drain even when encoding falls behind the display.
                            match rx.try_recv() {
                                Ok(next) => latest = next,
                                Err(mpsc::TryRecvError::Disconnected) => break,
                                Err(mpsc::TryRecvError::Empty) => {}
                            }
                        }
                    }
                    drop(pipe);
                    let _ = child.wait();
                });
                self.capture.recorder = Some(Recorder {
                    tx,
                    target,
                    window: capture_window,
                    size: dim,
                    next: Instant::now(),
                });
                self.shell.recording = true;
                self.shell.invalidate_overlay();
            }
            let r = self.capture.recorder.as_mut().unwrap();
            if r.size != dim {
                return Err("Capture size changed during recording".into());
            }
            if let Err(mpsc::TrySendError::Disconnected(_)) = r.tx.try_send(pixels) {
                return Err("Video encoder stopped".into());
            }
            r.next = Instant::now() + Duration::from_millis(1000 / 15);
        }
        Ok(())
    }
}
