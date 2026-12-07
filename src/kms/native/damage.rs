//! Scanout damage is relative to the displayed frame, even when rendering repairs an older slot.
use super::{Card, Head};
use crate::output_damage::{DamageSet, MAX_DAMAGE_RECTS, Region};
use arrayvec::ArrayVec;
use smithay::reexports::drm::control::{Device, atomic::AtomicModeReq, plane, property};
use std::{io, os::fd::AsFd, sync::Arc};

struct Blob {
    card: Arc<Card>,
    id: u64,
}
impl Blob {
    fn new(card: &Arc<Card>, bytes: &mut [u8]) -> io::Result<Self> {
        let blob = drm_ffi::mode::create_property_blob(card.as_fd(), bytes)?;
        Ok(Self {
            card: card.clone(),
            id: blob.blob_id.into(),
        })
    }
}
impl Drop for Blob {
    fn drop(&mut self) {
        let _ = self.card.destroy_property_blob(self.id);
    }
}

struct PlaneClips {
    plane: plane::Handle,
    prop: property::Handle,
    original: Option<Blob>,
}

// fbcon can replace its cursor-damage blob between plane discovery and takeover.
fn save_original(
    card: &Arc<Card>,
    plane: plane::Handle,
    prop: property::Handle,
    mut id: u64,
) -> io::Result<Option<Blob>> {
    for attempt in 0..3 {
        if id == 0 {
            return Ok(None);
        }
        match card.get_property_blob(id) {
            Ok(mut bytes) => return Blob::new(card, &mut bytes).map(Some),
            Err(e) if attempt < 2 && e.kind() == io::ErrorKind::NotFound => {
                id = card
                    .get_properties(plane)?
                    .into_iter()
                    .find(|(key, _)| *key == prop)
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::NotFound, "Plane damage property disappeared")
                    })?
                    .1;
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

#[derive(Default, Clone, Copy)]
pub(super) struct Report {
    pub blob: u64,
    pub rects: usize,
    pub pixels: i64,
    pub planes: usize,
    pub created: bool,
    pub rejected: bool,
}

pub(super) struct Clips {
    card: Arc<Card>,
    planes: Vec<PlaneClips>,
    enabled: bool,
    // The common two-region alternation needs at most two live userspace blob handles.
    recent: [Option<(DamageSet, Blob)>; 2],
}

fn encode(changes: &DamageSet) -> ArrayVec<u8, { MAX_DAMAGE_RECTS * 16 }> {
    let mut bytes = ArrayVec::new();
    for r in changes.as_slice() {
        for coordinate in [r.loc.x, r.loc.y, r.loc.x + r.size.w, r.loc.y + r.size.h] {
            bytes
                .try_extend_from_slice(&coordinate.to_ne_bytes())
                .unwrap();
        }
    }
    bytes
}

impl Clips {
    pub fn new(card: &Arc<Card>, heads: &[Head]) -> io::Result<Self> {
        let mut planes = Vec::new();
        for head in heads {
            if let Some(&(prop, initial)) = head.props.get("FB_DAMAGE_CLIPS") {
                // The previous owner's blob can disappear as soon as its plane state is replaced.
                let original = save_original(card, head.plane, prop, initial)?;
                planes.push(PlaneClips {
                    plane: head.plane,
                    prop,
                    original,
                });
            }
        }
        let enabled = !planes.is_empty()
            && std::env::var_os("STRATA_PROFILE_KMS_NO_DAMAGE_CLIPS").as_deref()
                != Some(std::ffi::OsStr::new("1"));
        Ok(Self {
            card: card.clone(),
            planes,
            enabled,
            recent: [None, None],
        })
    }

    pub fn prepare(&mut self, changes: &DamageSet, size: Region, continuous: bool) -> Report {
        if !self.enabled || !continuous || changes.as_slice().is_empty() {
            return Report::default();
        }
        let pixels = changes.pixels();
        if pixels >= i64::from(size.size.w) * i64::from(size.size.h) {
            return Report::default();
        }
        let hit = self.recent.iter().position(|entry| {
            entry
                .as_ref()
                .is_some_and(|(prior, _)| prior.as_slice() == changes.as_slice())
        });
        if let Some(index) = hit {
            self.recent.swap(0, index);
        } else {
            let Ok(blob) = Blob::new(&self.card, &mut encode(changes)) else {
                return Report::default();
            };
            self.recent[1] = self.recent[0].take();
            self.recent[0] = Some((changes.clone(), blob));
        }
        Report {
            blob: self.recent[0].as_ref().unwrap().1.id,
            rects: changes.as_slice().len(),
            planes: self.planes.len(),
            pixels,
            created: hit.is_none(),
            rejected: false,
        }
    }

    pub fn apply(&self, req: &mut AtomicModeReq, blob: u64) {
        if blob != 0 {
            for head in &self.planes {
                req.add_raw_property(head.plane.into(), head.prop, blob);
            }
        }
    }

    pub fn submit(
        &mut self,
        report: Report,
        mut commit: impl FnMut(&Self, u64) -> io::Result<()>,
    ) -> io::Result<Report> {
        match commit(self, report.blob) {
            Ok(()) => Ok(report),
            Err(e) if report.blob != 0 && rejected_hint(&e) => {
                commit(self, 0)?;
                if incompatible(&e) {
                    self.enabled = false;
                }
                Ok(Report {
                    rejected: true,
                    created: report.created,
                    ..Report::default()
                })
            }
            Err(e) => Err(e),
        }
    }

    // The first restore commit repaints the entire original image. Reapply its
    // advisory clips only afterwards, with the same framebuffer and geometry.
    pub fn restore_metadata(&self) -> io::Result<()> {
        let mut req = AtomicModeReq::new();
        let mut any = false;
        for head in &self.planes {
            if let Some(blob) = &head.original {
                req.add_raw_property(head.plane.into(), head.prop, blob.id);
                any = true;
            }
        }
        if any {
            self.card.atomic_commit(
                smithay::reexports::drm::control::AtomicCommitFlags::empty(),
                req,
            )?;
        }
        Ok(())
    }
}

fn incompatible(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::EINVAL | libc::ERANGE | libc::EOPNOTSUPP)
    )
}
fn rejected_hint(e: &io::Error) -> bool {
    incompatible(e) || matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::ENOMEM))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn attempt(failures: &[i32]) -> (io::Result<Report>, bool, Vec<u64>) {
        let file = tempfile::NamedTempFile::new().unwrap();
        let card = Arc::new(Card::open(file.path()).unwrap());
        let mut clips = Clips {
            card,
            planes: vec![],
            enabled: true,
            recent: [None, None],
        };
        let mut ids = Vec::new();
        let result = clips.submit(
            Report {
                blob: 71,
                rects: 2,
                ..Report::default()
            },
            |_, id| {
                let i = ids.len();
                ids.push(id);
                failures
                    .get(i)
                    .map_or(Ok(()), |e| Err(io::Error::from_raw_os_error(*e)))
            },
        );
        (result, clips.enabled, ids)
    }

    #[test]
    fn an_optional_hint_only_retries_a_rejected_submission() {
        let (ok, enabled, ids) = attempt(&[]);
        assert_eq!(ok.unwrap().blob, 71);
        assert!(enabled);
        assert_eq!(ids, [71]);
        for (e, keep) in [
            (libc::EINVAL, false),
            (libc::EOPNOTSUPP, false),
            (libc::ENOMEM, true),
        ] {
            let (ok, enabled, ids) = attempt(&[e]);
            let fallback = ok.unwrap();
            assert_eq!(
                (fallback.blob, fallback.rects, fallback.rejected),
                (0, 0, true)
            );
            assert_eq!(enabled, keep);
            assert_eq!(ids, [71, 0]);
        }
        let (failure, _, ids) = attempt(&[libc::EIO]);
        assert_eq!(failure.err().unwrap().raw_os_error(), Some(libc::EIO));
        assert_eq!(ids, [71]);
        let (failure, enabled, ids) = attempt(&[libc::EINVAL, libc::ENODEV]);
        assert_eq!(failure.err().unwrap().raw_os_error(), Some(libc::ENODEV));
        assert!(enabled);
        assert_eq!(ids, [71, 0]);
    }

    #[test]
    fn drm_rectangles_are_native_endian_and_end_exclusive() {
        let mut regions = DamageSet::from(Region::new((19, 7).into(), (3, 9).into()));
        regions.add(Region::new((82, 61).into(), (1, 1).into()));
        let coords: Vec<_> = encode(&regions)
            .chunks_exact(4)
            .map(|v| i32::from_ne_bytes(v.try_into().unwrap()))
            .collect();
        assert_eq!(coords, [19, 7, 22, 16, 82, 61, 83, 62]);
    }
}
