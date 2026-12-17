//! Compare legacy modifier events with default and per-surface feedback
//! received over the real Wayland connection. No direct scanout is implied.
use super::*;
use std::{collections::BTreeSet, os::unix::fs::FileExt};
use wayland_client::WEnum;
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_feedback_v1::{
    Event, TrancheFlags, ZwpLinuxDmabufFeedbackV1 as Feedback,
};

type Pair = (u32, u64);

#[derive(Default)]
pub(super) struct Report {
    table: Vec<Pair>,
    main: Option<Vec<u8>>,
    target: Option<Vec<u8>>,
    flags: Option<WEnum<TrancheFlags>>,
    indices: Vec<u16>,
    tranches: Vec<(Vec<u8>, WEnum<TrancheFlags>, Vec<Pair>)>,
    done: bool,
}

impl Dispatch<Feedback, ()> for Client {
    fn event(
        s: &mut Self,
        _: &Feedback,
        event: Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let r = &mut s.feedback;
        assert!(!r.done, "event after terminal feedback");
        match event {
            Event::MainDevice { device } => assert!(r.main.replace(device).is_none()),
            Event::FormatTable { fd, size } => {
                assert!(r.table.is_empty() && size > 0 && size % 16 == 0 && size <= 16 * 65536);
                let mut bytes = vec![0; size as usize];
                File::from(fd).read_exact_at(&mut bytes, 0).unwrap();
                for entry in bytes.chunks_exact(16) {
                    r.table.push((
                        u32::from_ne_bytes(entry[..4].try_into().unwrap()),
                        u64::from_ne_bytes(entry[8..].try_into().unwrap()),
                    ));
                }
            }
            Event::TrancheTargetDevice { device } => assert!(r.target.replace(device).is_none()),
            Event::TrancheFlags { flags } => assert!(r.flags.replace(flags).is_none()),
            Event::TrancheFormats { indices } => {
                assert_eq!(indices.len() % 2, 0);
                r.indices.extend(
                    indices
                        .chunks_exact(2)
                        .map(|p| u16::from_ne_bytes([p[0], p[1]])),
                );
            }
            Event::TrancheDone => {
                assert!(!r.indices.is_empty());
                let pairs = r
                    .indices
                    .drain(..)
                    .map(|i| r.table[usize::from(i)])
                    .collect();
                r.tranches
                    .push((r.target.take().unwrap(), r.flags.take().unwrap(), pairs));
            }
            Event::Done => {
                assert!(r.indices.is_empty() && r.target.is_none() && r.flags.is_none());
                r.done = true;
            }
            _ => panic!("unexpected feedback event"),
        }
    }
}

pub(super) fn verify(s: &mut Session, device: libc::dev_t, sampled: bool) -> Result<()> {
    let q = s.queue.handle();
    s.queue.roundtrip(&mut s.state)?;
    assert!(!s.state.legacy.is_empty());
    let mut reference = None;
    for version in 4..=6 {
        let dma: dma::ZwpLinuxDmabufV1 = s.globals.bind(&q, version..=version, ())?;
        for per_surface in [false, true] {
            let feedback = if per_surface {
                dma.get_surface_feedback(&s.surface, &q, ())
            } else {
                dma.get_default_feedback(&q, ())
            };
            s.queue.roundtrip(&mut s.state)?;
            let report = std::mem::take(&mut s.state.feedback);
            feedback.destroy();
            assert!(report.done);
            let id = device.to_ne_bytes().to_vec();
            assert_eq!(report.main, (version < 6).then(|| id.clone()));
            let flags = if version < 6 {
                TrancheFlags::empty()
            } else {
                TrancheFlags::Sampling
            };
            let mut listed = BTreeSet::new();
            for (target, usage, pairs) in &report.tranches {
                assert_eq!(target, &id);
                assert_eq!(*usage, WEnum::Value(flags));
                for pair in pairs {
                    assert!(
                        listed.insert(*pair),
                        "duplicate modifier across sampling tranches"
                    );
                }
            }
            assert_eq!(
                listed, s.state.legacy,
                "feedback lost or added a legacy modifier"
            );
            assert_eq!(report.table.len(), listed.len());
            assert!(!report.tranches.is_empty() && report.tranches.len() <= 2);
            let first = &report.tranches[0].2;
            if sampled {
                assert!(first.len() <= 32);
                for &(code, modifier) in first {
                    use smithay::backend::allocator::Modifier;
                    assert_ne!(Modifier::from(modifier), Modifier::Invalid);
                    assert!(
                        [
                            DrmFourcc::Argb8888,
                            DrmFourcc::Xrgb8888,
                            DrmFourcc::Xbgr8888,
                            DrmFourcc::Abgr8888,
                        ]
                        .iter()
                        .any(|f| *f as u32 == code)
                    );
                }
            } else {
                assert_eq!(report.tranches.len(), 1);
            }
            assert_eq!(first, reference.get_or_insert_with(|| first.clone()));
        }
        dma.destroy();
    }
    eprintln!(
        "Verified v3 modifiers and v4–v6 default + surface feedback: {} of {} first, sampled={sampled}",
        reference.unwrap().len(),
        s.state.legacy.len()
    );
    Ok(())
}
