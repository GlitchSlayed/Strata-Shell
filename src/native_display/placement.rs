//! Logical monitor placement stored as shared edges, so a fractional scale change preserves seams.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    Left,
    Right,
    Above,
    Below,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub monitor: String,
    pub anchor: String,
    pub edge: Edge,
    /// Offset along the shared edge in logical pixels. None aligns the two far edges.
    pub offset: Option<i32>,
}

#[derive(Clone, Debug)]
pub struct MonitorRect<'a> {
    pub name: &'a str,
    pub origin: [i32; 2],
    pub size: [i32; 2],
}

pub type Profile = Vec<Attachment>;

/// A different primary chooses its own profile. Remaining connectors can be enumerated in any order.
pub fn profile_key<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut names: Vec<_> = names.collect();
    if let Some(peers) = names.get_mut(1..) {
        peers.sort_unstable();
    }
    serde_json::to_string(&names).expect("connector names serialize as strings")
}

fn relation(a: &MonitorRect<'_>, b: &MonitorRect<'_>) -> Option<(Edge, Option<i32>, i64)> {
    let [x, y] = a.origin.map(i64::from);
    let [u, v] = b.origin.map(i64::from);
    let [w, h] = a.size.map(i64::from);
    let [bw, bh] = b.size.map(i64::from);
    let offset = |start, end| {
        if start != 0 && end {
            None
        } else {
            Some(start as i32)
        }
    };
    if y < v + bh && v < y + h {
        let d = offset(v - y, v + bh == y + h);
        if u == x + w {
            return Some((Edge::Right, d, (y + h).min(v + bh) - y.max(v)));
        }
        if u + bw == x {
            return Some((Edge::Left, d, (y + h).min(v + bh) - y.max(v)));
        }
    }
    if x < u + bw && u < x + w {
        let d = offset(u - x, u + bw == x + w);
        if v == y + h {
            return Some((Edge::Below, d, (x + w).min(u + bw) - x.max(u)));
        }
        if v + bh == y {
            return Some((Edge::Above, d, (x + w).min(u + bw) - x.max(u)));
        }
    }
    None
}

/// Prefer aligned, long seams when a monitor touches several neighbors. A short
/// incidental contact should not separate two aligned monitors when their scale changes.
pub fn capture(monitors: &[MonitorRect<'_>]) -> Option<Profile> {
    let mut placed = vec![false; monitors.len()];
    *placed.first_mut()? = true;
    let mut links = Vec::with_capacity(monitors.len() - 1);
    while links.len() < monitors.len() - 1 {
        let mut best: Option<((bool, i64), usize, usize, Edge, Option<i32>)> = None;
        for (i, anchor) in monitors.iter().enumerate().filter(|(i, _)| placed[*i]) {
            for (j, monitor) in monitors.iter().enumerate().filter(|(j, _)| !placed[*j]) {
                if let Some((edge, offset, span)) = relation(anchor, monitor) {
                    let priority = (offset.is_none() || offset == Some(0), span);
                    if best.as_ref().is_none_or(|(score, ..)| priority > *score) {
                        best = Some((priority, i, j, edge, offset));
                    }
                }
            }
        }
        let (_, i, j, edge, offset) = best?;
        placed[j] = true;
        links.push(Attachment {
            monitor: monitors[j].name.into(),
            anchor: monitors[i].name.into(),
            edge,
            offset,
        });
    }
    resolve(&links, monitors)?;
    Some(links)
}

/// Rebuild against actual logical dimensions. Invalid or overlapping saved layouts have no result.
pub fn resolve(links: &[Attachment], monitors: &[MonitorRect<'_>]) -> Option<Vec<[i32; 2]>> {
    let primary = monitors.first()?;
    if links.len() != monitors.len() - 1 || monitors.iter().any(|m| m.size.iter().any(|&n| n <= 0))
    {
        return None;
    }
    let sizes: BTreeMap<_, _> = monitors
        .iter()
        .map(|m| (m.name, m.size.map(i64::from)))
        .collect();
    let mut origins = BTreeMap::from([(primary.name, [0i64, 0])]);
    for link in links {
        let [x, y] = *origins.get(link.anchor.as_str())?;
        let [w, h] = sizes[link.anchor.as_str()];
        let [bw, bh] = *sizes.get(link.monitor.as_str())?;
        let offset = |a: i64, b: i64| {
            link.offset
                .map_or(a - b, |n| i64::from(n).clamp(1 - b, a - 1))
        };
        let pos = match link.edge {
            Edge::Right => [x + w, y + offset(h, bh)],
            Edge::Left => [x - bw, y + offset(h, bh)],
            Edge::Below => [x + offset(w, bw), y + h],
            Edge::Above => [x + offset(w, bw), y - bh],
        };
        if origins.insert(link.monitor.as_str(), pos).is_some() {
            return None;
        }
    }
    let mut occupied: Vec<[i64; 4]> = Vec::new();
    let mut result = Vec::with_capacity(monitors.len());
    for m in monitors {
        let [x, y] = *origins.get(m.name)?;
        let [w, h] = sizes[m.name];
        if occupied
            .iter()
            .any(|&[l, t, r, b]| x < r && x + w > l && y < b && y + h > t)
        {
            return None;
        }
        occupied.push([x, y, x + w, y + h]);
        i32::try_from(x + w).ok()?;
        i32::try_from(y + h).ok()?;
        result.push([x.try_into().ok()?, y.try_into().ok()?]);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn moving_and_rescaling_a_three_monitor_desktop_preserves_edges() {
        let mut heads = [
            MonitorRect {
                name: "A",
                origin: [0, 0],
                size: [1024, 768],
            },
            MonitorRect {
                name: "B",
                origin: [-800, 168],
                size: [800, 600],
            },
            MonitorRect {
                name: "C",
                origin: [-800, -432],
                size: [800, 600],
            },
        ];
        let layout = capture(&heads).unwrap();
        assert_eq!(resolve(&layout, &heads).unwrap(), heads.map(|h| h.origin));
        // Recreate the primary at 125%, preserving the bottom-aligned left seam.
        heads = [
            MonitorRect {
                name: "A",
                origin: [0, 0],
                size: [820, 615],
            },
            MonitorRect {
                name: "B",
                origin: [0, 0],
                size: [640, 480],
            },
            MonitorRect {
                name: "C",
                origin: [0, 0],
                size: [640, 480],
            },
        ];
        assert_eq!(
            resolve(&layout, &heads).unwrap(),
            [[0, 0], [-640, 135], [-640, -345]]
        );
        let mut invalid = layout;
        invalid[0].anchor = "missing".into();
        assert!(resolve(&invalid, &heads).is_none());
    }
}

#[cfg(test)]
mod rejection_tests {
    use super::*;
    #[test]
    fn primary_and_group_membership_select_profiles_independently_of_peer_order() {
        let key = |names: [&str; 3]| profile_key(names.into_iter());
        assert_eq!(key(["A", "B", "C"]), key(["A", "C", "B"]));
        assert_ne!(key(["A", "B", "C"]), key(["B", "A", "C"]));
        assert_ne!(key(["A", "B", "C"]), key(["A", "B", "D"]));
    }
    #[test]
    fn gaps_overlaps_and_cycles_are_rejected() {
        let mut heads = [
            MonitorRect {
                name: "A",
                size: [100, 100],
                origin: [0, 0],
            },
            MonitorRect {
                name: "B",
                size: [100, 100],
                origin: [101, 0],
            },
            MonitorRect {
                name: "C",
                size: [100, 100],
                origin: [100, 100],
            },
        ];
        assert!(capture(&heads).is_none());
        heads[1].origin = [99, 0];
        assert!(capture(&heads).is_none());
        heads[1].origin = [100, 0];
        let mut links = capture(&heads).unwrap();
        links[0].anchor = "C".into();
        assert!(resolve(&links, &heads).is_none());
        links[0].anchor = "A".into();
        links[1].anchor = "A".into();
        links[1].edge = Edge::Right;
        assert!(resolve(&links, &heads).is_none());
    }
}
