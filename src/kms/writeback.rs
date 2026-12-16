//! Kernel writeback regression for a dedicated VKMS guest.
use super::*;
use drm::{
    buffer::{Buffer, DrmFourcc},
    control::{AtomicCommitFlags, dumbbuffer::DumbBuffer},
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use smithay::backend::allocator::{
    Modifier,
    dmabuf::{Dmabuf, DmabufFlags},
};
use smithay::wayland::dmabuf::get_dmabuf;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::Arc;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
struct Storage<'a> {
    card: &'a Card,
    buffer: DumbBuffer,
}
impl<'a> Storage<'a> {
    fn allocate(card: &'a Card, size: (u32, u32)) -> io::Result<Self> {
        Ok(Self {
            card,
            buffer: card.create_dumb_buffer(size, DrmFourcc::Xrgb8888, 32)?,
        })
    }
    fn import<'d>(&self, device: &'d Card) -> io::Result<Framebuffer<'d>> {
        let fd = self
            .card
            .buffer_to_prime_fd(self.buffer.handle(), drm::CLOEXEC | drm::RDWR)?;
        Framebuffer::import(
            device,
            &frame::rgb_layout(fd, self.buffer.size(), self.buffer.pitch(), 0)?,
        )
    }
    fn region(
        &self,
        size: (u32, u32),
        origin: (u32, u32),
        modifier: Modifier,
    ) -> io::Result<Dmabuf> {
        let fd = self
            .card
            .buffer_to_prime_fd(self.buffer.handle(), drm::CLOEXEC | drm::RDWR)?;
        let mut layout = Dmabuf::builder(
            (size.0 as i32, size.1 as i32),
            DrmFourcc::Xrgb8888,
            modifier,
            DmabufFlags::empty(),
        );
        layout.add_plane(
            fd,
            origin.1 * self.buffer.pitch() + origin.0 * 4,
            self.buffer.pitch(),
        );
        layout
            .build()
            .ok_or_else(|| io::Error::other("missing test plane"))
    }
    fn paint(&mut self, color: impl Fn(u32, u32) -> [u8; 3]) -> io::Result<()> {
        let (w, h) = self.buffer.size();
        let pitch = self.buffer.pitch() as usize;
        let mut map = self.card.map_dumb_buffer(&mut self.buffer)?;
        for (y, row) in map.chunks_exact_mut(pitch).take(h as usize).enumerate() {
            for (x, pixel) in row.chunks_exact_mut(4).take(w as usize).enumerate() {
                let [r, g, b] = color(x as u32, y as u32);
                pixel.copy_from_slice(&[b, g, r, 0xff]);
            }
        }
        Ok(())
    }
}
impl Drop for Storage<'_> {
    fn drop(&mut self) {
        let _ = self.card.destroy_dumb_buffer(self.buffer);
    }
}

struct Restore<'a> {
    card: &'a Card,
    request: Option<AtomicModeReq>,
}
impl Restore<'_> {
    fn finish(&mut self) -> io::Result<()> {
        if let Some(req) = self.request.as_ref() {
            self.card
                .atomic_commit(AtomicCommitFlags::ALLOW_MODESET, req.clone())?;
            self.request = None;
        }
        Ok(())
    }
}
impl Drop for Restore<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.finish() {
            eprintln!("Restore VKMS output: {e}");
        }
    }
}

fn background(x: u32, y: u32) -> [u8; 3] {
    [(x % 211) as u8, (y % 197) as u8, 0x55]
}
fn patch(x: u32, y: u32) -> [u8; 3] {
    [0xe0, (x % 128) as u8, (y % 113) as u8]
}
const AT: (u32, u32) = (29, 47);
const PATCH: (u32, u32) = (137, 75);
fn expected(x: u32, y: u32) -> [u8; 3] {
    if (AT.0..AT.0 + PATCH.0).contains(&x) && (AT.1..AT.1 + PATCH.1).contains(&y) {
        patch(x - AT.0, y - AT.1)
    } else {
        background(x, y)
    }
}

#[test]
#[ignore = "submits frames to an explicitly selected disposable VKMS card with writeback"]
fn virtual_output_pixels_match_primary_and_overlay_frames() -> Result<()> {
    let path = std::env::var_os("STRATA_VKMS_TEST_CARD")
        .ok_or("set STRATA_VKMS_TEST_CARD to a dedicated virtual card")?;
    let open = || Card::open(Path::new(&path));
    let card = Arc::new(open()?);
    if card.get_driver()?.name() != OsStr::new("vkms") {
        return Err("writeback fixture requires the vkms driver".into());
    }
    card.set_client_capability(ClientCapability::Atomic, true)?;
    card.set_client_capability(ClientCapability::WritebackConnectors, true)?;
    let producer = open()?;
    let topology = Topology::read(&card, true)?;
    let writeback = topology
        .connectors
        .iter()
        .find(|c| c.interface() == connector::Interface::Writeback)
        .ok_or("No writeback connector")?
        .handle();
    let virtual_output = topology
        .connectors
        .iter()
        .find(|c| c.interface() == connector::Interface::Virtual)
        .ok_or("No virtual output")?;
    let crtc = topology
        .current(virtual_output)
        .ok_or("The fixture needs an active virtual CRTC")?;
    let (w, h) = card.get_crtc(crtc)?.mode().ok_or("No active mode")?.size();
    let size = (u32::from(w), u32::from(h));
    assert!(size.0 >= AT.0 + PATCH.0 && size.1 >= AT.1 + PATCH.1);
    let primary = topology
        .planes
        .iter()
        .find(|p| p.supports(crtc, PlaneType::Primary) && p.info.crtc() == Some(crtc))
        .ok_or("No active primary plane")?;
    let overlay = topology
        .planes
        .iter()
        .find(|p| p.supports(crtc, PlaneType::Overlay));
    if let Ok(expect) = std::env::var("STRATA_VKMS_EXPECT_OVERLAY") {
        match expect.as_str() {
            "0" => assert!(overlay.is_none(), "expected a primary-only VKMS fixture"),
            "1" => assert!(overlay.is_some(), "expected VKMS overlay support"),
            _ => return Err("STRATA_VKMS_EXPECT_OVERLAY must be 0 or 1".into()),
        }
    }
    let wb = properties(&card, writeback)?;
    let output_id = virtual_output.handle();
    let output_props = properties(&card, output_id)?;
    if wb["CRTC_ID"].1 != 0
        || topology
            .planes
            .iter()
            .any(|p| p.info.crtc() == Some(crtc) && p.info.handle() != primary.info.handle())
    {
        return Err(
            "Writeback fixture needs a dedicated output with only its primary plane active".into(),
        );
    }
    let mut restore = AtomicModeReq::new();
    frame::set(
        &mut restore,
        output_id,
        &output_props,
        "CRTC_ID",
        u32::from(crtc).into(),
    )?;
    for p in std::iter::once(primary).chain(overlay) {
        for name in [
            "FB_ID",
            "CRTC_ID",
            "SRC_X",
            "SRC_Y",
            "SRC_W",
            "SRC_H",
            "CRTC_X",
            "CRTC_Y",
            "CRTC_W",
            "CRTC_H",
            "rotation",
            "alpha",
            "FB_DAMAGE_CLIPS",
        ] {
            if let Some(&(_, value)) = p.props.get(name) {
                frame::set(&mut restore, p.info.handle(), &p.props, name, value)?;
            }
        }
    }
    frame::set(&mut restore, writeback, &wb, "CRTC_ID", wb["CRTC_ID"].1)?;
    let origin = match std::env::var("STRATA_VKMS_CLIENT_OFFSET").as_deref() {
        Ok("0") => (0, 0),
        Ok("1") | Err(_) => (3, 1),
        _ => return Err("STRATA_VKMS_CLIENT_OFFSET must be 0 or 1".into()),
    };
    for use_overlay in [false, true] {
        if use_overlay && overlay.is_none() {
            continue;
        }
        let make_layout = |size: (u32, u32),
                           modifier: Modifier,
                           color: fn(u32, u32) -> [u8; 3]|
         -> Result<Dmabuf> {
            let mut pixels = Storage::allocate(&producer, (size.0 + 9, size.1 + 2))?;
            pixels.paint(|x, y| {
                if x >= origin.0 && y >= origin.1 {
                    color(x - origin.0, y - origin.1)
                } else {
                    [255, 0, 255]
                }
            })?;
            Ok(pixels.region(size, origin, modifier)?)
        };
        let mut layouts = vec![make_layout(
            size,
            Modifier::Invalid,
            if use_overlay { background } else { expected },
        )?];
        if use_overlay {
            layouts.push(make_layout(PATCH, Modifier::Linear, patch)?);
        }
        let trace = tempfile::NamedTempFile::new()?;
        let profile = client_profile::ClientProfile::start(
            Path::new(&path),
            trace.path(),
            Some(virtual_output.to_string()),
            Some(card.clone()),
        )?;
        let validator = card.clone();
        let captured = crate::client_sync::tests::with_client_buffers(
            layouts,
            Some(profile),
            move |request| {
                let valid = Framebuffer::import(&validator, &request.buffer).is_ok();
                request.finish(valid);
            },
            |attachments| -> Result<()> {
                let layout = get_dmabuf(&attachments[0]).unwrap();
                let base_fb = Framebuffer::import(&card, layout)?;
                super::import::verify_framebuffer(&card, &base_fb, layout)?;
                let patch_fb = attachments
                    .get(1)
                    .map(|b| Framebuffer::import(&card, get_dmabuf(b).unwrap()))
                    .transpose()?;
                if let Some(fb) = &patch_fb {
                    super::import::verify_framebuffer(
                        &card,
                        fb,
                        get_dmabuf(&attachments[1]).unwrap(),
                    )?;
                }
                let mut sink = Storage::allocate(&producer, size)?;
                let dst_fb = sink.import(&card)?;
                let mut request = AtomicModeReq::new();
                frame::attach(
                    &mut request,
                    primary.info.handle(),
                    &primary.props,
                    crtc,
                    &base_fb,
                    (0, 0),
                    size,
                )?;
                if use_overlay {
                    let plane = overlay.unwrap();
                    frame::attach(
                        &mut request,
                        plane.info.handle(),
                        &plane.props,
                        crtc,
                        patch_fb.as_ref().unwrap(),
                        AT,
                        PATCH,
                    )?;
                    let mut scaled = request.clone();
                    frame::set(
                        &mut scaled,
                        plane.info.handle(),
                        &plane.props,
                        "CRTC_W",
                        u64::from(PATCH.0 + 1),
                    )?;
                    let error = frame::validate(&card, scaled)
                        .expect_err("VKMS overlay does not support scaling");
                    eprintln!("VKMS rejected scaled overlay: {error}");
                }
                frame::validate(&card, request.clone())?;
                // VKMS has a separate encoder for writeback. Route this CRTC solely to
                // that encoder for capture, then restore its virtual connector.
                frame::set(&mut request, output_id, &output_props, "CRTC_ID", 0)?;
                frame::set(
                    &mut request,
                    writeback,
                    &wb,
                    "CRTC_ID",
                    u32::from(crtc).into(),
                )?;
                frame::set(
                    &mut request,
                    writeback,
                    &wb,
                    "WRITEBACK_FB_ID",
                    u32::from(dst_fb.id).into(),
                )?;
                let mut fence: i32 = -1;
                // The kernel writes the sync_file fd during this ioctl. The slot lives through the call.
                frame::set(
                    &mut request,
                    writeback,
                    &wb,
                    "WRITEBACK_OUT_FENCE_PTR",
                    std::ptr::from_mut(&mut fence) as usize as u64,
                )?;
                card.atomic_commit(
                    AtomicCommitFlags::ALLOW_MODESET
                        | AtomicCommitFlags::NONBLOCK
                        | AtomicCommitFlags::PAGE_FLIP_EVENT,
                    request,
                )?;
                let mut guard = Restore {
                    card: &card,
                    request: Some(restore.clone()),
                };
                if fence < 0 {
                    return Err("Driver returned no writeback fence".into());
                }
                // The DRM ioctl returned a new owned descriptor.
                let fence = unsafe { OwnedFd::from_raw_fd(fence) };
                let mut fds = [PollFd::new(&fence, PollFlags::IN)];
                if poll(
                    &mut fds,
                    Some(&Timespec {
                        tv_sec: 5,
                        tv_nsec: 0,
                    }),
                )? != 1
                    || !fds[0].revents().contains(PollFlags::IN)
                {
                    return Err("Writeback fence did not complete".into());
                }
                let mut events = [PollFd::new(&*card, PollFlags::IN)];
                if poll(
                    &mut events,
                    Some(&Timespec {
                        tv_sec: 5,
                        tv_nsec: 0,
                    }),
                )? == 0
                {
                    return Err("KMS page flip timed out".into());
                }
                let flip = card
                    .receive_events()?
                    .find_map(|e| match e {
                        control::Event::PageFlip(f) if f.crtc == crtc => Some(f),
                        _ => None,
                    })
                    .ok_or("No matching CRTC page flip")?;
                eprintln!("Wayland attachments held at CRTC page flip {}", flip.frame);
                guard.finish()?;
                let pitch = sink.buffer.pitch() as usize;
                let pixels = producer.map_dumb_buffer(&mut sink.buffer)?;
                let result = image::RgbImage::from_fn(size.0, size.1, |x, y| {
                    let i = y as usize * pitch + x as usize * 4;
                    image::Rgb([pixels[i + 2], pixels[i + 1], pixels[i]])
                });
                let different = result
                    .enumerate_pixels()
                    .filter(|(x, y, c)| c.0 != expected(*x, *y))
                    .count();
                let label = if use_overlay { "overlay" } else { "primary" };
                eprintln!(
                    "VKMS {label} {}x{}: {different} differing RGB pixels",
                    size.0, size.1
                );
                if let Some(dir) = std::env::var_os("STRATA_VKMS_CAPTURE_DIR") {
                    result.save(Path::new(&dir).join(format!("{label}.png")))?;
                }
                if different != 0 {
                    return Err(
                        format!("{different} VKMS writeback pixels differed in {label}").into(),
                    );
                }
                Ok(())
            },
        );
        let contents = std::fs::read_to_string(trace.path())?;
        let rows = contents
            .lines()
            .map(serde_json::from_str::<Value>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let samples: Vec<_> = rows.iter().filter(|r| r["event"] == "buffer").collect();
        assert_eq!(samples.len(), if use_overlay { 2 } else { 1 });
        for sample in &samples {
            assert_eq!(sample["result"]["import"], "accepted");
            assert_eq!(sample["offsets"][0].as_u64().unwrap() > 0, origin != (0, 0));
            assert_eq!(sample["dropped_before"], 0);
            let primary = &sample["result"]["outputs"][0]["tested_routes"][0]["primary_planes"][0];
            if sample["width"] == size.0 {
                assert_eq!(primary["client_fullscreen"]["status"], "accepted");
            } else {
                assert_eq!(primary["client_fullscreen"]["status"], "error");
                assert!(
                    primary["overlays"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|p| p["unscaled"]["status"] == "accepted")
                );
            }
        }
        if let Some(directory) = std::env::var_os("STRATA_VKMS_CAPTURE_DIR") {
            std::fs::write(
                Path::new(&directory).join(if use_overlay {
                    "overlay.jsonl"
                } else {
                    "primary.jsonl"
                }),
                &contents,
            )?;
        }
        eprintln!(
            "{} Wayland attachments released after restoring scanout",
            samples.len()
        );
        captured?;
    }
    Ok(())
}
