//! Collect confirmations for one atomic commit across its selected controllers.
use super::{Card, Head};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use smithay::reexports::drm::control::{Device as _, Event, Events, PageFlipEvent, crtc};
use std::{
    io,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

/// A DRM read may contain several events in any controller order. Keep their
/// storage on the scanout worker across flips, including when profiling is off.
#[derive(Default)]
pub(super) struct FlipEvents {
    pub primary: Option<PageFlipEvent>,
    pub mirrors: Vec<PageFlipEvent>,
}
impl FlipEvents {
    pub fn reset(&mut self) {
        self.primary = None;
        self.mirrors.clear();
    }
    pub fn record(&mut self, heads: &[Head], event: PageFlipEvent) {
        if event.crtc == heads[0].crtc {
            self.primary.get_or_insert(event);
        } else if heads[1..].iter().any(|h| h.crtc == event.crtc)
            && !self.mirrors.iter().any(|seen| seen.crtc == event.crtc)
        {
            self.mirrors.push(event);
        }
    }
    pub fn count(&self) -> usize {
        usize::from(self.primary.is_some()) + self.mirrors.len()
    }

    /// A render worker probes with no deadline. A presentation waiter supplies a deadline.
    fn collect(
        &mut self,
        card: &Card,
        heads: &[Head],
        deadline: Option<Instant>,
    ) -> io::Result<bool> {
        while !self.finished(heads.len()) {
            let Some(events) = read_events(card, deadline)? else {
                return Ok(false);
            };
            for event in events {
                if let Event::PageFlip(flip) = event {
                    self.record(heads, flip);
                }
            }
        }
        Ok(true)
    }

    pub fn finished(&self, count: usize) -> bool {
        self.primary.is_some() && self.mirrors.len() + 1 == count
    }
}

/// Poll and read as a single operation. Each DRM file description must have only one reader.
fn read_events(
    card: &Card,
    deadline: Option<Instant>,
) -> io::Result<Option<impl Iterator<Item = Event>>> {
    loop {
        let left = deadline.map(|end| end.saturating_duration_since(Instant::now()));
        if left.is_some_and(|time| time.is_zero()) {
            return Ok(None);
        }
        let left = left.unwrap_or_default();
        let timeout = Timespec {
            tv_sec: left.as_secs() as _,
            tv_nsec: left.subsec_nanos().into(),
        };
        let mut fds = [PollFd::new(card, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => return Ok(None),
            Err(rustix::io::Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
            Ok(_) if !fds[0].revents().contains(PollFlags::IN) => {
                return Err(io::Error::other("DRM device disconnected"));
            }
            Ok(_) => (),
        }
        let mut events: Events = match card.receive_events() {
            Ok(events) => events,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let first = events.next().ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "DRM event stream closed")
        })?;
        return Ok(Some(std::iter::once(first).chain(events)));
    }
}

struct Routing {
    reading: bool,
    // Each output can have only one unconfirmed commit per controller.
    slots: Vec<(crtc::Handle, Option<PageFlipEvent>)>,
}

pub(super) struct FlipRouter {
    state: Mutex<Routing>,
    changed: Condvar,
}

impl FlipRouter {
    pub(super) fn new(controllers: impl Iterator<Item = crtc::Handle>) -> Self {
        Self {
            state: Mutex::new(Routing {
                reading: false,
                slots: controllers.map(|id| (id, None)).collect(),
            }),
            changed: Condvar::new(),
        }
    }

    fn collect(
        &self,
        card: &Card,
        heads: &[Head],
        local: &mut FlipEvents,
        deadline: Option<Instant>,
    ) -> io::Result<bool> {
        let mut state = self.state.lock().unwrap();
        loop {
            for (crtc, slot) in &mut state.slots {
                if slot.is_some() && heads.iter().any(|head| head.crtc == *crtc) {
                    local.record(heads, slot.take().unwrap());
                }
            }
            if local.finished(heads.len()) {
                return Ok(true);
            }
            if state.reading {
                let Some(end) = deadline else {
                    return Ok(false);
                };
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(false);
                }
                (state, _) = self.changed.wait_timeout(state, left).unwrap();
                continue;
            }
            state.reading = true;
            drop(state);
            let batch = read_events(card, deadline);
            state = self.state.lock().unwrap();
            state.reading = false;
            self.changed.notify_all();
            let Some(events) = batch? else {
                return Ok(false);
            };
            for event in events {
                if let Event::PageFlip(flip) = event
                    && let Some((_, slot)) =
                        state.slots.iter_mut().find(|(crtc, _)| *crtc == flip.crtc)
                {
                    slot.get_or_insert(flip);
                }
            }
        }
    }
}

impl super::Connector {
    fn collect_flips(&self, local: &mut FlipEvents, deadline: Option<Instant>) -> io::Result<bool> {
        if let Some(router) = &self.flip_router {
            router.collect(&self.card, &self.heads, local, deadline)
        } else {
            local.collect(&self.card, &self.heads, deadline)
        }
    }

    pub(super) fn probe_flip(&self, local: &mut FlipEvents) -> io::Result<bool> {
        self.collect_flips(local, None)
    }

    pub(super) fn wait_flip(&self, local: &mut FlipEvents) -> io::Result<()> {
        if self.collect_flips(local, Some(Instant::now() + Duration::from_secs(5)))? {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Incomplete KMS page flip",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::drm::control;

    use std::{
        fs::File,
        io::Write,
        os::{fd::OwnedFd, unix::net::UnixStream},
    };

    fn socket_card() -> (Card, UnixStream) {
        let (read, write) = UnixStream::pair().unwrap();
        (
            Card {
                file: File::from(OwnedFd::from(read)),
                imports: Default::default(),
            },
            write,
        )
    }

    fn head(id: u32) -> Head {
        Head {
            crtc: control::from_u32(id).unwrap(),
            plane: control::from_u32(id + 8).unwrap(),
            props: Default::default(),
        }
    }

    // Linux drm_event_vblank, including its 64-bit user_data field.
    fn packet(crtc: u32, sequence: u32) -> Vec<u8> {
        [
            drm_ffi::DRM_EVENT_FLIP_COMPLETE,
            32,
            0,
            0,
            1,
            100,
            sequence,
            crtc,
        ]
        .map(u32::to_ne_bytes)
        .concat()
    }

    #[test]
    fn independent_output_can_present_while_a_mirror_confirmation_is_missing() {
        let (card, mut write) = socket_card();
        let mirrors = [head(7), head(8)];
        let independent = [head(11)];
        let router = FlipRouter::new(mirrors.iter().chain(&independent).map(|h| h.crtc));
        let mut progress = FlipEvents::default();
        let mut other = FlipEvents::default();
        let deadline = Instant::now() + Duration::from_secs(3);
        write
            .write_all(&[packet(7, 30), packet(99, 4), packet(11, 109)].concat())
            .unwrap();
        assert!(
            !router
                .collect(&card, &mirrors, &mut progress, None)
                .unwrap()
        );
        assert_eq!(progress.count(), 1);
        // No additional bytes are readable. The other controller's event must still exist.
        assert!(
            router
                .collect(&card, &independent, &mut other, None)
                .unwrap()
        );
        assert_eq!(other.primary.as_ref().unwrap().frame, 109);
        std::thread::scope(|scope| {
            let waiter =
                scope.spawn(|| router.collect(&card, &mirrors, &mut progress, Some(deadline)));
            while !router.state.lock().unwrap().reading {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            other.reset();
            assert!(
                !router
                    .collect(&card, &independent, &mut other, None)
                    .unwrap()
            );
            write.write_all(&packet(11, 110)).unwrap();
            assert!(
                router
                    .collect(&card, &independent, &mut other, Some(deadline))
                    .unwrap()
            );
            assert_eq!(other.primary.as_ref().unwrap().frame, 110);
            assert!(!waiter.is_finished());
            write.write_all(&packet(8, 92)).unwrap();
            assert!(waiter.join().unwrap().unwrap());
        });
        assert_eq!(progress.primary.unwrap().frame, 30);
        assert_eq!(progress.mirrors[0].frame, 92);
        other.reset();
        assert!(
            !router
                .collect(&card, &independent, &mut other, Some(Instant::now()))
                .unwrap()
        );
        drop(write);
        assert!(
            router
                .collect(&card, &independent, &mut other, Some(deadline))
                .is_err()
        );
    }

    #[test]
    fn probing_a_partial_flip_preserves_it_for_the_blocking_waiter() {
        let (card, mut write) = socket_card();
        let heads = [head(7), head(8)];
        let mut events = FlipEvents::default();
        assert!(!events.collect(&card, &heads, None).unwrap());
        write
            .write_all(&[packet(8, 20), packet(8, 20), packet(9, 10)].concat())
            .unwrap();
        assert!(!events.collect(&card, &heads, None).unwrap());
        assert_eq!(events.count(), 1);
        assert!(!events.collect(&card, &heads, Some(Instant::now())).unwrap());
        write.write_all(&packet(7, 80)).unwrap();
        assert!(
            events
                .collect(&card, &heads, Some(Instant::now() + Duration::from_secs(1)))
                .unwrap()
        );
        assert_eq!(events.primary.as_ref().unwrap().frame, 80);
        assert_eq!(events.mirrors[0].frame, 20);
        events.reset();
        write
            .write_all(&[packet(7, 81), packet(8, 21)].concat())
            .unwrap();
        assert!(events.collect(&card, &heads, None).unwrap());
        drop(write);
        assert!(
            events
                .collect(&card, &heads, Some(Instant::now() + Duration::from_secs(1)))
                .unwrap()
        ); // no read after the complete probe
        events.reset();
        assert!(events.collect(&card, &heads, None).is_err());
    }

    #[test]
    fn flip_barrier_waits_for_every_selected_controller_in_any_event_order() {
        let make = |id| Head {
            crtc: control::from_u32(id).unwrap(),
            plane: control::from_u32(id + 8).unwrap(),
            props: Default::default(),
        };
        let heads = [make(1), make(2), make(3)];
        let event = |id| PageFlipEvent {
            crtc: control::from_u32(id).unwrap(),
            frame: id,
            duration: Duration::from_secs(id.into()),
        };
        let mut barrier = FlipEvents::default();
        for id in [4, 2, 2, 3] {
            barrier.record(&heads, event(id));
            assert!(!barrier.finished(3));
        }
        barrier.record(&heads, event(1));
        assert!(barrier.finished(3));
        assert_eq!(barrier.primary.as_ref().unwrap().frame, 1);
        assert_eq!(barrier.mirrors.len(), 2);
        barrier.reset();
        barrier.record(&heads, event(1));
        assert!(!barrier.finished(3));
    }
}

#[cfg(test)]
mod vkms {
    use super::*;
    use crate::kms::native::{Connector, Scanout};
    use smithay::reexports::drm::Device as _;
    use std::{path::Path, thread};

    #[test]
    #[ignore = "requires two active mixed-refresh monitors on a disposable VKMS card"]
    fn staggered_mirror_events_survive_transfer_to_the_waiter() -> Result<(), super::super::Error> {
        let path =
            std::env::var_os("STRATA_VKMS_TEST_CARD").ok_or("missing STRATA_VKMS_TEST_CARD")?;
        let card = Card::open(Path::new(&path))?;
        if card.get_driver()?.name() != "vkms" {
            return Err("the mirror fixture requires the vkms driver".into());
        }
        drop(card);
        let output = Connector::open_groups(path.as_ref(), &[vec!["Virtual-2".into(), "Virtual-1".into()]])?.remove(0);
        assert_eq!(output.heads.len(), 2);
        let mut scanout = Scanout::new(output.clone())?;
        let damage = crate::output_damage::Region::from_size(output.mode.size).into();
        let timeout = Timespec {
            tv_sec: 5,
            tv_nsec: 0,
        };
        let mut partial = 0;
        let mut previous = None;
        for _ in 0..64 {
            scanout.submit_composited(None, &damage)?;
            // Place the scheduler probe at the first readable event. VKMS may
            // deliver both events together when the two vblank phases coincide.
            let mut fds = [PollFd::new(&*output.card, PollFlags::IN)];
            assert_eq!(poll(&mut fds, Some(&timeout))?, 1);
            let complete = output.probe_flip(&mut scanout.events)?;
            assert_eq!(complete, scanout.events.count() == 2);
            if !complete {
                assert_eq!(scanout.events.count(), 1);
                partial += 1;
            }
            let mut events = std::mem::take(&mut scanout.events);
            thread::scope(|scope| {
                scope
                    .spawn(|| output.wait_flip(&mut events))
                    .join()
                    .unwrap()
            })?;
            let sequences = [
                events.primary.as_ref().unwrap().frame,
                events.mirrors[0].frame,
            ];
            if let Some(last) = previous {
                for (seq, prev) in sequences.into_iter().zip(last) {
                    assert!((1..=i32::MAX as u32).contains(&seq.wrapping_sub(prev)));
                }
            }
            previous = Some(sequences);
            scanout.events = events;
            scanout.retire_composited();
        }
        assert!(
            partial > 0,
            "expected staggered vblank events across the 64 commits"
        );
        eprintln!("64 confirmed mirror groups, {partial} partial probes");
        Ok(())
    }
}
