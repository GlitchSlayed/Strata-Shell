//! The DRM timings that every connector in a scanout group can use.
use super::{Card, Error, Head, Properties, frame};
use smithay::{
    output::Mode,
    reexports::drm::control::{self, Device, atomic::AtomicModeReq, connector, crtc},
};
use strata_shell::native_display::mode::Mode as Choice;

pub(crate) fn choice(mode: Mode) -> Choice {
    Choice {
        width: mode.size.w,
        height: mode.size.h,
        refresh_mhz: mode.refresh,
    }
}
pub(crate) fn logical(m: Choice) -> Mode {
    Mode {
        size: (m.width, m.height).into(),
        refresh: m.refresh_mhz,
    }
}

pub(super) struct Catalog {
    active: std::sync::atomic::AtomicUsize,
    choices: Vec<(Choice, Vec<control::Mode>)>,
    properties: Vec<Properties>,
    routes: Vec<(crtc::Handle, Vec<(connector::Handle, String)>)>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModeUse {
    Apply,
    Restore,
}

fn same_timing(a: control::Mode, b: control::Mode) -> bool {
    a.size() == b.size()
        && a.clock() == b.clock()
        && a.hsync() == b.hsync()
        && a.vsync() == b.vsync()
        && a.hskew() == b.hskew()
        && a.vscan() == b.vscan()
        && a.flags() == b.flags()
}
impl Catalog {
    pub fn discover(
        card: &Card,
        groups: &[(crtc::Handle, Vec<&connector::Info>)],
        initial: Mode,
    ) -> Result<Self, Error> {
        let mut startup = Vec::new();
        let mut properties = Vec::new();
        let mut supported = Vec::new();
        for (crtc, members) in groups {
            startup.push(card.get_crtc(*crtc)?.mode().ok_or("Inactive monitor")?);
            properties.push(crate::kms::properties(card, *crtc)?);
            let common: Vec<_> = members[0]
                .modes()
                .iter()
                .copied()
                .filter(|m| {
                    m.hsync().2 != 0
                        && m.vsync().2 != 0
                        && members[1..]
                            .iter()
                            .all(|conn| conn.modes().iter().any(|&peer| same_timing(*m, peer)))
                })
                .collect();
            supported.push(common);
        }
        let initial = choice(initial);
        let mut choices = vec![(initial, startup)];
        for &timing in &supported[0] {
            let m = choice(timing.into());
            if m == initial || choices.iter().any(|(existing, _)| *existing == m) {
                continue;
            }
            let timings = supported
                .iter()
                .map(|list| list.iter().copied().find(|t| choice((*t).into()) == m))
                .collect::<Option<Vec<_>>>();
            if let Some(timings) = timings {
                choices.push((m, timings));
            }
        }
        Ok(Self {
            active: Default::default(),
            choices,
            properties,
            routes: groups
                .iter()
                .map(|(crtc, members)| {
                    (
                        *crtc,
                        members
                            .iter()
                            .map(|conn| (conn.handle(), conn.to_string()))
                            .collect(),
                    )
                })
                .collect(),
        })
    }
    pub fn list(&self) -> impl Iterator<Item = Choice> + '_ {
        self.choices.iter().map(|(choice, _)| *choice)
    }
    pub fn current(&self) -> Mode {
        logical(self.choices[self.active.load(std::sync::atomic::Ordering::Acquire)].0)
    }
    pub fn publish(&self, index: usize) {
        self.active
            .store(index, std::sync::atomic::Ordering::Release);
    }
    pub fn index(&self, choice: Choice) -> std::io::Result<usize> {
        self.choices
            .iter()
            .position(|(mode, _)| *mode == choice)
            .ok_or_else(|| std::io::Error::other("Unsupported monitor mode"))
    }
    /// Inspect the live routes only for display configuration transactions.
    pub fn validate(&self, card: &Card, requested: Choice, usage: ModeUse) -> std::io::Result<()> {
        use std::io::Error;
        let index = self.index(requested)?;
        let active = self.active.load(std::sync::atomic::Ordering::Acquire);
        let current = &self.choices[active].1;
        let target = &self.choices[index].1;
        let resources = card.resource_handles()?;
        for (head, (crtc, members)) in self.routes.iter().enumerate() {
            if !card
                .get_crtc(*crtc)?
                .mode()
                .is_some_and(|live| same_timing(live, current[head]))
            {
                return Err(Error::other(
                    "The active monitor timing changed. Reopen Displays.",
                ));
            }
            for (handle, _) in members {
                // A hotplug notification can precede the kernel's cached status
                // and EDID update, particularly while a DRM master is active.
                let conn = card.get_connector(*handle, true)?;
                let connected = conn.state() == connector::State::Connected;
                if usage == ModeUse::Apply && !connected {
                    return Err(Error::other(format!("{conn} is disconnected")));
                }
                if live_crtc(card, &conn)? != Some(*crtc) {
                    return Err(Error::other(format!("The controller for {conn} changed")));
                }
                // An unplugged connector may still own its original scanout. In
                // that case it is safe to undo a preview before it reconnects.
                if connected
                    && !conn.modes().iter().any(|&m| same_timing(m, target[head]))
                    && !(conn.modes().is_empty() && same_timing(current[head], target[head]))
                {
                    return Err(Error::other(format!(
                        "{conn} no longer advertises this timing"
                    )));
                }
            }
        }
        for &handle in resources.connectors() {
            if self
                .routes
                .iter()
                .any(|(_, members)| members.iter().any(|(expected, _)| *expected == handle))
            {
                continue;
            }
            let other = card.get_connector(handle, false)?;
            if live_crtc(card, &other)?
                .is_some_and(|live| self.routes.iter().any(|(crtc, _)| *crtc == live))
            {
                return Err(Error::other(format!(
                    "The selected controller also drives {other}"
                )));
            }
        }
        Ok(())
    }
    pub fn connector_count(&self) -> usize {
        self.routes.iter().map(|(_, members)| members.len()).sum()
    }

    pub fn disconnected(&self, card: &Card) -> std::io::Result<Vec<String>> {
        let mut absent = Vec::new();
        for (_, members) in &self.routes {
            for (handle, name) in members {
                match card.get_connector(*handle, true) {
                    Ok(conn) if conn.state() == connector::State::Connected => continue,
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
                absent.push(name.clone());
            }
        }
        Ok(absent)
    }
    pub fn bind<'a>(
        &self,
        card: &'a Card,
        heads: &[Head],
        req: &mut AtomicModeReq,
        index: usize,
    ) -> std::io::Result<Vec<frame::ModeBlob<'a>>> {
        let timings = &self.choices[index].1;
        heads
            .iter()
            .zip(timings)
            .zip(&self.properties)
            .map(|((head, &timing), props)| {
                let blob = frame::ModeBlob::new(card, timing)?;
                frame::set(req, head.crtc, props, "MODE_ID", blob.id)?;
                Ok(blob)
            })
            .collect()
    }
}

fn live_crtc(card: &Card, conn: &connector::Info) -> std::io::Result<Option<crtc::Handle>> {
    match conn.current_encoder() {
        Some(encoder) => Ok(card.get_encoder(encoder)?.crtc()),
        None => Ok(None),
    }
}
