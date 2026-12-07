//! Assign a distinct compatible overlay plane to each controller in a mirror group.
use super::{Head, Plane};
use smithay::reexports::drm::control::PlaneType;
use std::collections::BTreeSet;

pub(super) struct OverlayRoutes {
    planes: Vec<Plane>,
    groups: Vec<Vec<usize>>,
}

impl OverlayRoutes {
    pub fn new(planes: Vec<Plane>, heads: &[Head], driver: &str) -> Self {
        let planes: Vec<_> = planes
            .into_iter()
            .filter(|p| {
                p.info.crtc().is_none()
                    && p.kind() == Some(PlaneType::Overlay as u64)
                    && p.props.get("FB_DAMAGE_CLIPS").is_none_or(|v| v.1 == 0)
                    && p.props.get("COLOR_PIPELINE").is_none_or(|v| v.1 == 0)
            })
            .collect();
        let formats: BTreeSet<_> = planes
            .iter()
            .flat_map(|p| p.info.formats().iter().copied())
            .collect();
        let mut groups = Vec::new();
        for format in formats {
            let choices: Vec<Vec<usize>> = heads
                .iter()
                .map(|head| {
                    planes
                        .iter()
                        .enumerate()
                        .filter(|(_, plane)| {
                            plane.supports(head.crtc, PlaneType::Overlay)
                                && plane.info.formats().contains(&format)
                                && match (head.props.get("zpos"), plane.props.get("zpos")) {
                                    (Some(base), Some(top)) => top.1 > base.1,
                                    (None, None) => driver == "vkms",
                                    _ => false,
                                }
                        })
                        .map(|(index, _)| index)
                        .collect()
                })
                .collect();
            let mut available = vec![true; planes.len()];
            while let Some(group) = assign(&choices, &available) {
                for &index in &group {
                    available[index] = false;
                }
                if !groups.contains(&group) {
                    groups.push(group);
                }
            }
        }
        Self { planes, groups }
    }

    pub fn for_format(&self, format: u32) -> impl Iterator<Item = usize> + '_ {
        self.groups
            .iter()
            .enumerate()
            .filter(move |(_, group)| {
                group
                    .iter()
                    .all(|&i| self.planes[i].info.formats().contains(&format))
            })
            .map(|(index, _)| index)
    }

    pub fn members(&self, index: usize) -> impl Iterator<Item = &Plane> {
        self.groups[index].iter().map(|&i| &self.planes[i])
    }
}

// An augmenting path can move an earlier controller off the only plane a later
// one can use. This runs at discovery, before any framebuffer imports or flips.
fn assign(choices: &[Vec<usize>], available: &[bool]) -> Option<Vec<usize>> {
    fn place(
        head: usize,
        choices: &[Vec<usize>],
        seen: &mut [bool],
        owner: &mut [Option<usize>],
    ) -> bool {
        for &plane in &choices[head] {
            if std::mem::replace(&mut seen[plane], true) {
                continue;
            }
            if owner[plane].is_none_or(|prior| place(prior, choices, seen, owner)) {
                owner[plane] = Some(head);
                return true;
            }
        }
        false
    }
    let mut owner = vec![None; available.len()];
    let mut seen = vec![false; available.len()];
    for head in 0..choices.len() {
        for (seen, available) in seen.iter_mut().zip(available) {
            *seen = !*available;
        }
        if !place(head, choices, &mut seen, &mut owner) {
            return None;
        }
    }
    let mut group = vec![0; choices.len()];
    for (plane, head) in owner.into_iter().enumerate() {
        if let Some(head) = head {
            group[head] = plane;
        }
    }
    Some(group)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_planes_are_distinct_and_can_be_reassigned() {
        let choices = [vec![0, 1], vec![0]];
        assert_eq!(assign(&choices, &[true, true]), Some(vec![1, 0]));
        assert_eq!(assign(&choices, &[true, false]), None);
        assert_eq!(assign(&[vec![0], vec![0]], &[true]), None);
        assert_eq!(assign(&[vec![0, 1]], &[false, true]), Some(vec![1]));
    }
}
