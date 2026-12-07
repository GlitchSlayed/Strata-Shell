//! KMS connector discovery and kernel validation of candidate primary and overlay frames.
pub(crate) mod client_profile;
mod frame;
mod import;
pub(crate) mod native;
#[cfg(test)]
mod writeback;

use frame::{Framebuffer, ModeBlob};
use serde::Serialize;
use serde_json::{Value, json};
use smithay::reexports::drm::{
    self, ClientCapability, Device as _,
    control::{
        self, Device as _, PlaneType, ResourceHandle, atomic::AtomicModeReq, connector, crtc,
        plane, property,
    },
};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsStr,
    fs::{File, OpenOptions},
    io,
    os::fd::{AsFd, BorrowedFd},
    path::Path,
};

struct Card {
    file: File,
    imports: std::sync::Mutex<()>,
}
impl Card {
    fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            file: OpenOptions::new().read(true).write(true).open(path)?,
            imports: Default::default(),
        })
    }
}
impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}
impl drm::Device for Card {}
impl control::Device for Card {}
type Properties = BTreeMap<String, (property::Handle, u64)>;

fn properties(device: &Card, object: impl ResourceHandle) -> io::Result<Properties> {
    device
        .get_properties(object)?
        .into_iter()
        .map(|(id, value)| {
            let info = device.get_property(id)?;
            Ok((info.name().to_string_lossy().into_owned(), (id, value)))
        })
        .collect()
}
struct Plane {
    info: plane::Info,
    props: Properties,
    crtcs: Vec<crtc::Handle>,
}
impl Plane {
    fn kind(&self) -> Option<u64> {
        self.props.get("type").map(|p| p.1)
    }
    fn supports(&self, crtc: crtc::Handle, kind: PlaneType) -> bool {
        self.kind() == Some(kind as u64)
            && self.crtcs.contains(&crtc)
            && self.info.crtc().is_none_or(|used| used == crtc)
    }
}
fn mode_info(mode: control::Mode) -> Value {
    let refresh = (mode.hsync().2 != 0 && mode.vsync().2 != 0)
        .then(|| smithay::output::Mode::from(mode).refresh);
    json!({"width":mode.size().0, "height":mode.size().1, "refresh_millihz":refresh,
        "preferred":mode.mode_type().contains(control::ModeTypeFlags::PREFERRED)})
}
#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    Accepted,
    Error { reason: String, errno: Option<i32> },
    AllocationError { reason: String, errno: Option<i32> },
}
impl From<io::Result<()>> for Outcome {
    fn from(result: io::Result<()>) -> Self {
        match result {
            Ok(()) => Self::Accepted,
            Err(e) => Self::Error {
                reason: e.to_string(),
                errno: e.raw_os_error(),
            },
        }
    }
}
#[derive(Serialize)]
struct OverlayCheck {
    plane: u32,
    unscaled: Outcome,
    fit_output: Outcome,
}
#[derive(Serialize)]
struct PrimaryCheck {
    plane: u32,
    primary_test: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_fullscreen: Option<Outcome>,
    overlays: Vec<OverlayCheck>,
}
#[derive(Serialize)]
struct CheckedRoute {
    crtc: u32,
    mode: Value,
    primary_planes: Vec<PrimaryCheck>,
}

struct Topology {
    resources: control::ResourceHandles,
    connectors: Vec<connector::Info>,
    encoders: BTreeMap<u32, control::encoder::Info>,
    planes: Vec<Plane>,
}
impl Topology {
    fn read(card: &Card, universal: bool) -> io::Result<Self> {
        let resources = card.resource_handles()?;
        let connectors = resources
            .connectors()
            .iter()
            .map(|&id| card.get_connector(id, false))
            .collect::<io::Result<_>>()?;
        let encoders = resources
            .encoders()
            .iter()
            .map(|&id| Ok((id.into(), card.get_encoder(id)?)))
            .collect::<io::Result<_>>()?;
        let mut planes = Vec::new();
        if universal {
            for id in card.plane_handles()? {
                let info = card.get_plane(id)?;
                planes.push(Plane {
                    crtcs: resources.filter_crtcs(info.possible_crtcs()),
                    props: properties(card, id)?,
                    info,
                });
            }
        }
        Ok(Self {
            resources,
            connectors,
            encoders,
            planes,
        })
    }
    fn current(&self, conn: &connector::Info) -> Option<crtc::Handle> {
        self.encoders
            .get(&u32::from(conn.current_encoder()?))?
            .crtc()
    }
    fn routes(&self, conn: &connector::Info) -> Vec<crtc::Handle> {
        let possible = conn
            .encoders()
            .iter()
            .filter_map(|id| self.encoders.get(&u32::from(*id)))
            .flat_map(|enc| self.resources.filter_crtcs(enc.possible_crtcs()))
            .collect::<Vec<_>>();
        let occupied = self
            .connectors
            .iter()
            .filter_map(|c| self.current(c))
            .collect();
        available_routes(self.current(conn), &possible, &occupied)
    }
}

fn available_routes<T: Eq + std::hash::Hash + Copy>(
    current: Option<T>,
    possible: &[T],
    occupied: &HashSet<T>,
) -> Vec<T> {
    if let Some(current) = current {
        return vec![current];
    }
    let mut seen = HashSet::new();
    possible
        .iter()
        .copied()
        .filter(|id| !occupied.contains(id) && seen.insert(*id))
        .collect()
}

fn allocation_error(error: &io::Error) -> Outcome {
    Outcome::AllocationError {
        reason: error.to_string(),
        errno: error.raw_os_error(),
    }
}
fn trial(
    card: &Card,
    base: &AtomicModeReq,
    plane: &Plane,
    crtc: crtc::Handle,
    buffer: &Framebuffer,
    position: (u32, u32),
    size: (u32, u32),
) -> Outcome {
    let mut req = base.clone();
    Outcome::from(
        frame::attach(
            &mut req,
            plane.info.handle(),
            &plane.props,
            crtc,
            buffer,
            position,
            size,
        )
        .and_then(|_| frame::validate(card, req)),
    )
}

struct Check<'a> {
    card: &'a Card,
    producer: &'a Card,
    topology: &'a Topology,
}
impl Check<'_> {
    fn route(
        &self,
        conn: &connector::Info,
        crtc: crtc::Handle,
        client: Option<&Framebuffer>,
    ) -> io::Result<CheckedRoute> {
        let info = self.card.get_crtc(crtc)?;
        let mode = info
            .mode()
            .or_else(|| {
                conn.modes()
                    .iter()
                    .find(|m| m.mode_type().contains(control::ModeTypeFlags::PREFERRED))
                    .copied()
            })
            .or_else(|| conn.modes().first().copied())
            .ok_or_else(|| io::Error::other("No connector mode"))?;
        let (w, h) = mode.size();
        if w == 0 || h == 0 {
            return Err(io::Error::other("Empty connector mode"));
        }
        let size = (u32::from(w), u32::from(h));
        let blob = ModeBlob::new(self.card, mode)?;
        let mut base = AtomicModeReq::new();
        let connector = conn.handle();
        frame::set(
            &mut base,
            connector,
            &properties(self.card, connector)?,
            "CRTC_ID",
            u32::from(crtc).into(),
        )?;
        let crtc_props = properties(self.card, crtc)?;
        frame::set(&mut base, crtc, &crtc_props, "MODE_ID", blob.id)?;
        frame::set(&mut base, crtc, &crtc_props, "ACTIVE", 1)?;
        // Build an exclusive primary frame even if the live CRTC uses extra planes.
        for plane in self
            .topology
            .planes
            .iter()
            .filter(|p| p.info.crtc() == Some(crtc))
        {
            for key in ["FB_ID", "CRTC_ID"] {
                frame::set(&mut base, plane.info.handle(), &plane.props, key, 0)?;
            }
        }
        let full = Framebuffer::prime_rgb(self.card, self.producer, size);
        let patch_size = ((size.0 / 2).max(1), (size.1 / 2).max(1));
        let mut synthetic_patch = None;
        let mut attempts = Vec::new();
        for primary in self
            .topology
            .planes
            .iter()
            .filter(|p| p.supports(crtc, PlaneType::Primary))
        {
            let id = primary.info.handle();
            let client_fullscreen =
                client.map(|sample| trial(self.card, &base, primary, crtc, sample, (0, 0), size));
            let mut primary_frame = base.clone();
            let primary_test = match &full {
                Ok(buffer) => Outcome::from(
                    frame::attach(
                        &mut primary_frame,
                        id,
                        &primary.props,
                        crtc,
                        buffer,
                        (0, 0),
                        size,
                    )
                    .and_then(|_| frame::validate(self.card, primary_frame.clone())),
                ),
                Err(e) => allocation_error(e),
            };
            let mut overlays = Vec::new();
            if matches!(primary_test, Outcome::Accepted) {
                for plane in self
                    .topology
                    .planes
                    .iter()
                    .filter(|p| p.supports(crtc, PlaneType::Overlay))
                {
                    let patch = match client {
                        Some(sample) => Ok(sample),
                        None => synthetic_patch
                            .get_or_insert_with(|| {
                                Framebuffer::prime_rgb(self.card, self.producer, patch_size)
                            })
                            .as_ref(),
                    };
                    let (unscaled, fit_output) = match patch {
                        Ok(buffer) => {
                            let position = (
                                size.0.saturating_sub(buffer.size.0) / 2,
                                size.1.saturating_sub(buffer.size.1) / 2,
                            );
                            (
                                trial(
                                    self.card,
                                    &primary_frame,
                                    plane,
                                    crtc,
                                    buffer,
                                    position,
                                    buffer.size,
                                ),
                                trial(self.card, &primary_frame, plane, crtc, buffer, (0, 0), size),
                            )
                        }
                        Err(e) => (allocation_error(e), allocation_error(e)),
                    };
                    overlays.push(OverlayCheck {
                        plane: plane.info.handle().into(),
                        unscaled,
                        fit_output,
                    });
                }
            }
            attempts.push(PrimaryCheck {
                plane: id.into(),
                primary_test,
                client_fullscreen,
                overlays,
            });
        }
        Ok(CheckedRoute {
            crtc: crtc.into(),
            mode: mode_info(mode),
            primary_planes: attempts,
        })
    }
}

pub fn run(path: &Path, selected: Option<&OsStr>) -> Result<(), Box<dyn std::error::Error>> {
    let card = Card::open(path)
        .map_err(|e| io::Error::new(e.kind(), format!("Open {}: {e}", path.display())))?;
    let driver = card.get_driver()?;
    let atomic = card.set_client_capability(ClientCapability::Atomic, true);
    let universal = atomic.is_ok()
        || card
            .set_client_capability(ClientCapability::UniversalPlanes, true)
            .is_ok();
    let topology = Topology::read(&card, universal)?;
    let producer = Card::open(path)?;
    let check = Check {
        card: &card,
        producer: &producer,
        topology: &topology,
    };
    let mut outputs = Vec::new();
    let mut accepted = false;
    for conn in &topology.connectors {
        let name = conn.to_string();
        if selected.is_some_and(|s| s != OsStr::new(&name)) {
            continue;
        }
        let mut routes = Vec::new();
        if atomic.is_ok() && conn.state() == connector::State::Connected {
            for crtc in topology.routes(conn) {
                match check.route(conn, crtc, None) {
                    Ok(route) => {
                        accepted |= route
                            .primary_planes
                            .iter()
                            .any(|p| matches!(p.primary_test, Outcome::Accepted));
                        routes.push(serde_json::to_value(route)?);
                    }
                    Err(error) => routes
                        .push(json!({"crtc":u32::from(crtc),"error":Outcome::from(Err(error))})),
                }
            }
        }
        let props = properties(&card, conn.handle())?;
        outputs.push(json!({"name":name,"connection":format!("{:?}",conn.state()),"current_crtc":topology.current(conn).map(u32::from),
            "vrr_capable":props.get("vrr_capable").map(|v|v.1!=0),"modes":conn.modes().iter().copied().map(mode_info).collect::<Vec<_>>(),"tested_routes":routes}));
    }
    if selected.is_some() && outputs.is_empty() {
        return Err("Requested KMS connector was not found".into());
    }
    let planes:Vec<_> = topology.planes.iter().map(|plane| {
        let role=[PlaneType::Primary,PlaneType::Overlay,PlaneType::Cursor].into_iter().find(|kind|plane.kind()==Some(*kind as u64));
        json!({"id":u32::from(plane.info.handle()), "role":role.map(|kind|format!("{kind:?}")),
            "current_crtc":plane.info.crtc().map(u32::from), "possible_crtcs":plane.crtcs.iter().copied().map(u32::from).collect::<Vec<_>>(),
            "zpos":plane.props.get("zpos").map(|p|p.1), "in_fence":plane.props.contains_key("IN_FENCE_FD"), "damage_clips":plane.props.contains_key("FB_DAMAGE_CLIPS"),
            "formats":plane.info.formats().iter().map(|code|String::from_utf8_lossy(&code.to_le_bytes()).into_owned()).collect::<Vec<_>>()})
    }).collect();
    let report = json!({"driver":driver.name().to_string_lossy(),"card":path.display().to_string(),"atomic":Outcome::from(atomic),
        "test_only":true,"buffer":"PRIME-imported XRGB8888 dumb allocation","connectors":outputs,"planes":planes});
    println!("{}", serde_json::to_string_pretty(&report)?);
    if !accepted {
        return Err("No primary plane accepted the test frame".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_active_routes_and_excludes_busy_controllers_for_new_outputs() {
        let occupied = HashSet::from([2, 3]);
        assert_eq!(available_routes(Some(3), &[1, 2, 3], &occupied), [3]);
        assert_eq!(available_routes(None, &[2, 4, 1, 4, 3], &occupied), [4, 1]);
        assert!(available_routes(None, &[2, 3], &occupied).is_empty());
    }
}
