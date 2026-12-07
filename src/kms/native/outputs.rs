//! A shared scanout image for the connectors explicitly selected on one card.
use super::{Card, Error, OverlayRoutes, Properties, Topology};
use smithay::{
    output::{Mode, PhysicalProperties},
    reexports::drm::{
        Device as _,
        control::{Device as _, PlaneType, connector, crtc, plane},
    },
};
use std::ffi::OsString;
use std::path::PathBuf;

pub(crate) struct Selection {
    pub card: PathBuf,
    pub groups: Vec<Vec<String>>,
}

impl Selection {
    pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Option<Self>, Error> {
        let mut args = args.into_iter();
        let mut primary = None;
        let mut groups = vec![Vec::new()];
        let name = |arg: Option<OsString>| -> Result<String, Error> {
            arg.and_then(|s| s.into_string().ok())
                .filter(|s| !s.is_empty() && !s.starts_with('-'))
                .ok_or_else(|| "Expected a DRM connector name".into())
        };
        while let Some(arg) = args.next() {
            if arg == "--kms" {
                if primary.is_some() {
                    return Err("Specify --kms once per session".into());
                }
                let card = args.next().ok_or("--kms requires CARD CONNECTOR")?;
                primary = Some((PathBuf::from(card), name(args.next())?));
            } else if arg == "--mirror" {
                groups.last_mut().unwrap().push(name(args.next())?);
            } else if arg == "--extend" {
                groups.push(vec![name(args.next())?]);
            }
        }
        let Some((card, first)) = primary else {
            if groups.len() != 1 || !groups[0].is_empty() {
                return Err("--mirror and --extend require --kms CARD CONNECTOR".into());
            }
            return Ok(None);
        };
        groups[0].insert(0, first);
        let mut seen = std::collections::HashSet::new();
        for name in groups.iter().flatten() {
            if !seen.insert(name) {
                return Err(format!("Duplicate connector {name}").into());
            }
        }
        Ok(Some(Self { card, groups }))
    }
}

pub(super) struct Head {
    pub crtc: crtc::Handle,
    pub plane: plane::Handle,
    pub props: Properties,
}

pub(super) struct Outputs {
    pub adaptive_sync: super::adaptive_sync::Controls,
    pub heads: Vec<Head>,
    pub mode: Mode,
    pub catalog: super::modes::Catalog,
    pub physical: PhysicalProperties,
    pub overlays: OverlayRoutes,
}

/// Mutter 51.1's fractional monitor-density policy, in Wayland 1/120 units.
/// A mirror group uses the primary connector's physical dimensions.
pub(super) fn automatic_scale(pixels: (i32, i32), mm: (i32, i32)) -> u32 {
    let (width, height) = (i64::from(pixels.0), i64::from(pixels.1));
    if width <= 0 || height <= 0 || mm.0 <= 0 || mm.1 <= 0
        || matches!(mm, (16, 9 | 10) | (160, 90 | 100) | (1600, 900 | 1000))
    {
        return 120;
    }
    let inches = f64::from(mm.0).hypot(f64::from(mm.1)) / 25.4;
    let target_dpi = if inches < 20.0 { 135.0 } else { 110.0 };
    let ideal = (width as f64).hypot(height as f64) / (inches * target_dpi);
    let mut best = 120;
    let mut error = (ideal - 1.0).abs();
    for denominator in 1..=4 {
        for numerator in denominator..=4 * denominator {
            let units = 120 * numerator / denominator;
            let divisor = i64::from(units);
            let (w, h) = (width * 120, height * 120);
            if w % divisor != 0 || h % divisor != 0 || (w / divisor) * (h / divisor) < 600 * 600 {
                continue;
            }
            let difference = (ideal - f64::from(units) / 120.0).abs();
            if difference < error || (difference == error && units < best) {
                best = units;
                error = difference;
            }
        }
    }
    best
}

impl Outputs {
    pub fn select(card: &Card, topology: &mut Topology, names: &[String]) -> Result<Self, Error> {
        let mut controllers = Vec::new();
        let mut modes = Vec::<Mode>::new();
        let mut physical = None;
        for name in names {
            let conn = topology
                .connectors
                .iter()
                .find(|c| c.to_string() == *name && c.state() == connector::State::Connected)
                .ok_or_else(|| format!("KMS connector {name} is unavailable"))?;
            let crtc = topology
                .current(conn)
                .ok_or_else(|| format!("{name} needs an active CRTC"))?;
            if controllers.contains(&crtc) {
                continue;
            }
            let mode: Mode = card
                .get_crtc(crtc)?
                .mode()
                .ok_or_else(|| format!("{name} needs an active mode"))?
                .into();
            if modes.first().is_some_and(|first| first.size != mode.size) {
                return Err(format!(
                    "Mirroring requires matching active pixel dimensions on {name}"
                )
                .into());
            }
            if physical.is_none() {
                let (w, h) = conn.size().unwrap_or_default();
                physical = Some(PhysicalProperties {
                    size: (w as i32, h as i32).into(),
                    subpixel: conn.subpixel().into(),
                    make: card.get_driver()?.name().to_string_lossy().into_owned(),
                    model: name.clone(),
                    serial_number: "Unknown".into(),
                });
            }
            controllers.push(crtc);
            modes.push(mode);
        }
        for other in &topology.connectors {
            if topology
                .current(other)
                .is_some_and(|crtc| controllers.contains(&crtc))
                && !names.contains(&other.to_string())
            {
                return Err(
                    format!("Selected CRTC also drives {other}. Include it with --mirror").into(),
                );
            }
        }
        let physical = physical.ok_or("No KMS connector selected")?;
        let mode = modes.into_iter().min_by_key(|m| m.refresh).unwrap();
        let groups = controllers.iter().map(|&crtc| {
            let members = topology.connectors.iter().filter(|c| names.contains(&c.to_string()) && topology.current(c)==Some(crtc)).collect();
            (crtc,members)
        }).collect::<Vec<_>>();
        let catalog = super::modes::Catalog::discover(card,&groups,mode)?;
        let planes = &mut topology.planes;
        let mut heads = Vec::new();
        for crtc in controllers {
            let index = planes
                .iter()
                .position(|p| p.info.crtc() == Some(crtc) && p.supports(crtc, PlaneType::Primary))
                .ok_or("Selected output needs an active primary plane")?;
            let primary = planes.remove(index);
            if planes.iter().any(|p| p.info.crtc() == Some(crtc)) {
                return Err("Selected output already uses additional planes".into());
            }
            heads.push(Head {
                crtc,
                plane: primary.info.handle(),
                props: primary.props,
            });
        }
        let adaptive_sync = super::adaptive_sync::Controls::discover(card, &topology.connectors, names, &heads);
        // A plane can route to several CRTCs. Assign it to at most one independent
        // group so another worker cannot take it or restore it during our scanout.
        let overlays = planes.extract_if(.., |plane| {
            plane.info.crtc().is_none() && heads.iter().any(|head| plane.supports(head.crtc, PlaneType::Overlay))
        }).collect();
        let overlays = OverlayRoutes::new(overlays, &heads, &physical.make);
        Ok(Self {
            adaptive_sync,
            heads,
            catalog,
            mode,
            physical,
            overlays,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_scaling_matches_panel_density_and_logical_area() {
        // 27-inch 4K monitor, 14-inch 4K and QHD laptops, VKMS test tablet.
        assert_eq!(automatic_scale((3840, 2160), (600, 340)), 180);
        assert_eq!(automatic_scale((3840, 2160), (310, 174)), 300);
        assert_eq!(automatic_scale((2560, 1440), (310, 174)), 200);
        assert_eq!(automatic_scale((1024, 768), (150, 110)), 160);
        // Fractional candidates must divide both axes and leave at least 360,000 logical pixels.
        assert_eq!(automatic_scale((1366, 768), (150, 110)), 120);
        assert_eq!(automatic_scale((800, 600), (95, 70)), 120);
    }

    #[test]
    fn missing_or_aspect_only_physical_dimensions_use_one_to_one_pixels() {
        for mm in [(0, 0), (0, 320), (1600, 900), (1600, 1000), (16, 10), (16, 9), (160, 100), (160, 90)] {
            assert_eq!(automatic_scale((3840, 2160), mm), 120);
        }
    }

    #[test]
    fn explicit_mirror_selection_keeps_primary_and_rejects_ambiguous_routes() {
        let parse = |args: &str| Selection::parse(args.split_whitespace().map(OsString::from));
        assert!(parse("--fullscreen").unwrap().is_none());
        let pick = parse("--mirror DP-2 --kms /dev/dri/card1 DP-1 --mirror HDMI-A-1")
            .unwrap()
            .unwrap();
        assert_eq!(pick.groups[0], ["DP-1", "DP-2", "HDMI-A-1"]);
        assert_eq!(pick.card, PathBuf::from("/dev/dri/card1"));
        let extended = parse("--kms card DP-1 --mirror DP-2 --extend HDMI-A-1 --mirror DP-3 --extend DP-4").unwrap().unwrap();
        assert_eq!(extended.groups, [vec!["DP-1", "DP-2"], vec!["HDMI-A-1", "DP-3"], vec!["DP-4"]]);
        for bad in [
            "--mirror DP-2",
            "--extend DP-2",
            "--kms card DP-1 --extend",
            "--kms card DP-1 --extend DP-2 --mirror DP-1",
            "--kms card DP-1 --mirror",
            "--kms card DP-1 --mirror --inspect",
            "--kms card DP-1 --mirror DP-1",
            "--kms card DP-1 --kms card DP-2",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
