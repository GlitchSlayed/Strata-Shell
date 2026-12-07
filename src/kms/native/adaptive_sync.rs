//! Apply a VRR policy to the whole selected mirror group, retaining startup state per CRTC.
use super::{Card, Head};
use crate::kms::properties;
use smithay::reexports::drm::control::{
    AtomicCommitFlags, Device, atomic::AtomicModeReq, connector, crtc, property,
};
use std::{io, path::PathBuf, sync::OnceLock};
use strata_shell::native_display::RefreshStatus;
use std::sync::Mutex;

struct Target {
    crtc: crtc::Handle,
    property: Option<property::Handle>,
    initial: bool,
}

pub(super) struct Controls {
    names: Vec<String>,
    targets: Vec<Target>,
    supported: bool,
    status: OnceLock<(PathBuf, Mutex<RefreshStatus>)>,
}

impl Controls {
    pub(super) fn discover(
        card: &Card,
        connectors: &[connector::Info],
        names: &[String],
        heads: &[Head],
    ) -> Self {
        let capable = names.iter().all(|name| {
            connectors
                .iter()
                .find(|conn| &conn.to_string() == name)
                .and_then(|conn| properties(card, conn.handle()).ok())
                .and_then(|props| props.get("vrr_capable").copied())
                .is_some_and(|(_, value)| value != 0)
        });
        let targets: Vec<_> = heads
            .iter()
            .map(|head| {
                let prop = properties(card, head.crtc)
                    .ok()
                    .and_then(|p| p.get("VRR_ENABLED").copied());
                Target {
                    crtc: head.crtc,
                    property: prop.map(|(id, _)| id),
                    initial: prop.is_some_and(|(_, v)| v != 0),
                }
            })
            .collect();
        let supported =
            capable && !targets.is_empty() && targets.iter().all(|t| t.property.is_some());
        Self {
            names: names.to_vec(),
            supported,
            targets,
            status: OnceLock::new(),
        }
    }

    pub(super) fn attach_status(
        &self,
        path: PathBuf,
        automatic_scale_120: u32,
        extended_groups: usize,
    ) {
        let status = RefreshStatus {
            connectors: self.names.clone(),
            disconnected: Vec::new(),
            extended_groups,
            automatic_scale_120: Some(automatic_scale_120),
            supported: self.supported,
            enabled: self.initial_enabled(),
            error: None,
        };
        if self.status.set((path, Mutex::new(status))).is_ok()
            && let Some((path, state)) = self.status.get()
            && let Err(error) = state.lock().unwrap().publish(path)
        {
            eprintln!("Could not publish native display status: {error}");
        }
    }

    fn initial_enabled(&self) -> Option<bool> {
        let first = self.targets.first()?.initial;
        self.targets.iter().all(|t| t.property.is_some() && t.initial == first).then_some(first)
    }

    pub(super) fn attached(&self) -> bool {
        self.status.get().is_some()
    }

    // Scale, connector detection and refresh policy can change on different threads.
    fn update(&self, change: impl FnOnce(&mut RefreshStatus)) {
        let Some((path, state)) = self.status.get() else { return };
        let mut current = state.lock().unwrap();
        let mut next = current.clone();
        change(&mut next);
        if next != *current || !path.exists() {
            match next.publish(path) {
                Ok(()) => *current = next,
                Err(error) => eprintln!("Could not publish native display status: {error}"),
            }
        }
    }

    pub(super) fn update_scale(&self, value: u32) {
        self.update(|s| s.automatic_scale_120 = Some(value));
    }

    pub(super) fn connectors_changed(&self, disconnected: Vec<String>) {
        self.update(|s| s.disconnected = disconnected);
    }

    fn publish(&self, applied: Option<bool>, error: Option<String>) {
        self.update(|s| {
            s.enabled = applied.or_else(|| self.initial_enabled());
            s.error = error;
        });
    }

    fn property_changes(
        &self,
        from: Option<bool>,
        to: Option<bool>,
    ) -> impl Iterator<Item = (crtc::Handle, property::Handle, bool)> {
        self.targets.iter().filter_map(move |target| {
            let desired = to.unwrap_or(target.initial);
            (desired != from.unwrap_or(target.initial)).then_some((
                target.crtc,
                target.property?,
                desired,
            ))
        })
    }

    /// None selects each controller's own value from before Strata acquired the output.
    fn change(
        &self,
        from: Option<bool>,
        to: Option<bool>,
        mut commit: impl FnMut(AtomicCommitFlags, AtomicModeReq) -> io::Result<()>,
    ) -> io::Result<()> {
        if to == from {
            return Ok(());
        }
        if !self.supported {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Adaptive sync unavailable on this output",
            ));
        }
        let mut req = AtomicModeReq::new();
        let mut changed = false;
        for (crtc, property, desired) in self.property_changes(from, to) {
            req.add_raw_property(crtc.into(), property, u64::from(desired));
            changed = true;
        }
        if changed {
            commit(AtomicCommitFlags::TEST_ONLY, req.clone())?;
            commit(AtomicCommitFlags::empty(), req)?;
        }
        Ok(())
    }
}

impl Drop for Controls {
    fn drop(&mut self) {
        if let Some((path, _)) = self.status.get() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[derive(Default)]
pub(super) struct Policy {
    requested: Option<bool>,
    applied: Option<bool>,
}

impl Policy {
    pub(super) fn changed(&self, requested: Option<bool>) -> bool {
        self.requested != requested
    }

    pub(super) fn apply(&mut self, controls: &Controls, requested: Option<bool>, card: &Card) {
        self.apply_with(controls, requested, |flags, req| {
            card.atomic_commit(flags, req)
        });
    }

    fn apply_with(
        &mut self,
        controls: &Controls,
        requested: Option<bool>,
        commit: impl FnMut(AtomicCommitFlags, AtomicModeReq) -> io::Result<()>,
    ) {
        if !self.changed(requested) {
            return;
        }
        self.requested = requested;
        let error = match controls.change(self.applied, requested, commit) {
            Ok(()) => {
                self.applied = requested;
                None
            }
            Err(e) => {
                eprintln!("Native adaptive sync on {}: {e}", controls.names.join(", "));
                Some(e.to_string())
            }
        };
        controls.publish(self.applied, error);
    }

    pub(super) fn restore(&self, controls: &Controls, card: &Card) {
        if let Err(e) = controls.change(self.applied, None, |flags, req| {
            card.atomic_commit(flags, req)
        }) {
            eprintln!(
                "Could not restore adaptive sync on {}: {e}",
                controls.names.join(", ")
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;

    fn controls(initial: &[bool], supported: bool) -> Controls {
        let targets = initial
            .iter()
            .enumerate()
            .map(|(i, &initial)| Target {
                crtc: NonZeroU32::new(i as u32 + 1).unwrap().into(),
                property: Some(NonZeroU32::new(9).unwrap().into()),
                initial,
            })
            .collect();
        Controls {
            names: vec!["DP-1".into(), "DP-2".into()],
            supported,
            targets,
            status: OnceLock::new(),
        }
    }

    #[test]
    fn connection_scale_and_policy_preserve_each_others_status() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("display");
        let group = controls(&[true, true], true);
        group.attach_status(path.clone(), 120, 1);
        std::thread::scope(|scope| {
            scope.spawn(|| group.update_scale(180));
            scope.spawn(|| group.connectors_changed(vec!["DP-2".into()]));
            scope.spawn(|| group.publish(Some(false), None));
        });
        let status = RefreshStatus::read(&path).unwrap();
        assert_eq!(status.disconnected, ["DP-2"]);
        assert_eq!(status.automatic_scale_120, Some(180));
        assert_eq!(status.enabled, Some(false));
        assert_eq!(status.extended_groups, 1);
        group.connectors_changed(vec![]);
        let bytes = std::fs::read_to_string(path).unwrap();
        assert!(!bytes.contains("disconnected"));
        assert!(serde_json::from_str::<RefreshStatus>(&bytes).unwrap().disconnected.is_empty());
    }

    #[test]
    fn each_controller_recovers_its_own_initial_property() {
        let controls = controls(&[false, true], true);
        let writes = |from, to| {
            controls
                .property_changes(from, to)
                .map(|(crtc, property, value)| (u32::from(crtc), u32::from(property), value))
                .collect::<Vec<_>>()
        };
        assert_eq!(writes(None, Some(true)), [(1, 9, true)]);
        assert_eq!(
            writes(Some(true), Some(false)),
            [(1, 9, false), (2, 9, false)]
        );
        assert_eq!(writes(Some(false), None), [(2, 9, true)]);
        assert_eq!(writes(Some(true), None), [(1, 9, false)]);
    }

    #[test]
    fn mixed_initial_state_is_restored_after_checked_group_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status");
        let controls = controls(&[false, true], true);
        controls.attach_status(path.clone(), 180, 0);
        let read = || RefreshStatus::read(&path).unwrap();
        assert_eq!(read().enabled, None);
        let mut policy = Policy::default();
        for (to, expected) in [
            (Some(true), Some(true)),
            (Some(false), Some(false)),
            (None, None),
        ] {
            let mut flags = Vec::new();
            policy.apply_with(&controls, to, |f, _| {
                flags.push(f);
                Ok(())
            });
            assert_eq!(
                flags,
                [AtomicCommitFlags::TEST_ONLY, AtomicCommitFlags::empty()]
            );
            assert_eq!(read().enabled, expected);
            assert!(read().error.is_none());
            policy.apply_with(&controls, to, |_, _| panic!("duplicate commit"));
        }
        drop(controls);
        assert!(!path.exists());
    }

    #[test]
    fn failed_test_or_commit_keeps_last_accepted_policy() {
        for reject in [AtomicCommitFlags::TEST_ONLY, AtomicCommitFlags::empty()] {
            let controls = controls(&[false, false], true);
            let mut policy = Policy::default();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("status");
            controls.attach_status(path.clone(), 180, 0);
            policy.apply_with(&controls, Some(false), |_, _| {
                panic!("already at requested value")
            });
            let mut calls = Vec::new();
            policy.apply_with(&controls, Some(true), |flags, _| {
                calls.push(flags);
                if flags == reject {
                    Err(io::Error::other("driver rejected change"))
                } else {
                    Ok(())
                }
            });
            assert_eq!(calls[0], AtomicCommitFlags::TEST_ONLY);
            assert_eq!(calls.len(), if reject.is_empty() { 2 } else { 1 });
            let result = RefreshStatus::read(&path).unwrap();
            assert_eq!(result.enabled, Some(false));
            assert_eq!(result.error.as_deref(), Some("driver rejected change"));
            policy.apply_with(&controls, Some(true), |_, _| {
                panic!("retrying without a new request")
            });
            policy.apply_with(&controls, None, |_, _| {
                panic!("initial state already active")
            });
            assert!(RefreshStatus::read(&path).unwrap().error.is_none());
        }
    }

    #[test]
    fn incapable_mirror_member_prevents_an_atomic_request() {
        let controls = controls(&[false, false], false);
        let err = controls
            .change(None, Some(true), |_, _| {
                panic!("unsupported group committed")
            })
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    }
}

#[cfg(test)]
mod vkms {
    use super::*;
    use crate::kms::native::{Connector, Scanout};
    use smithay::reexports::drm::Device as _;
    use std::{path::Path, sync::Arc};

    #[test]
    #[ignore = "requires two active controllers on a disposable VKMS card"]
    fn writable_crtc_properties_round_trip_through_atomic_commits_and_drop()
    -> Result<(), super::super::Error> {
        let path = std::env::var_os("STRATA_VKMS_TEST_CARD").ok_or("missing VKMS test card")?;
        let card = Card::open(Path::new(&path))?;
        if card.get_driver()?.name() != "vkms" {
            return Err("requires the vkms driver".into());
        }
        drop(card);
        let mut output = Connector::open_groups(path.as_ref(), &[vec!["Virtual-2".into(), "Virtual-1".into()]])?.remove(0);
        // VKMS exposes the real CRTC property while its virtual connectors lack
        // a refresh range. Exercise the ioctl below the connector capability gate.
        let controls = &mut Arc::get_mut(&mut output).unwrap().adaptive_sync;
        assert!(!controls.supported);
        assert_eq!(controls.targets.len(), 2);
        assert!(controls.targets.iter().all(|t| t.property.is_some()));
        controls.supported = true;
        let read_values = || -> io::Result<Vec<bool>> {
            output
                .heads
                .iter()
                .map(|h| Ok(properties(&output.card, h.crtc)?["VRR_ENABLED"].1 != 0))
                .collect()
        };
        let original = read_values()?;
        let mut scanout = Scanout::new(output.clone())?;
        for enabled in [true, false, true] {
            scanout
                .refresh_policy
                .apply(&output.adaptive_sync, Some(enabled), &output.card);
            assert_eq!(read_values()?, vec![enabled; 2]);
            println!("VRR_ENABLED on both virtual CRTCs = {enabled}");
        }
        drop(scanout);
        assert_eq!(read_values()?, original);
        println!("Restored VRR_ENABLED = {original:?}");
        Ok(())
    }
}
